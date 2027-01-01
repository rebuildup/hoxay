//! Live terminal-foundation leg (issue #938, L1d of the #908 CPUI
//! migration program): mounts the real `ProductApp` on `Offscreen` +
//! `Context` against an **isolated** herdr session's real PTY and
//! drives the acceptance sequence — cell-grid paint, key input, paste,
//! scroll, selection, resize and the attach lifecycle — through the
//! product's real input path (`Context::inject_input`, the vendored
//! offscreen input hook from `vendor/cpui/PATCH.md` "Thirteenth
//! addition").
//!
//! Every check is judged by evidence outside the renderer where the
//! wire allows it: typed/pasted text is read back through
//! `herdr pane read` (server-side terminal truth, AGENTS.md §3),
//! scroll movement through `herdr api snapshot`'s
//! `panes[].scroll.offset_from_bottom`, and outbound frames through
//! the attach's own diagnostic outbox ledger
//! (`terminal_input`/`terminal_resize`/`terminal_scroll`/
//! `terminal_mouse`). The cell-grid check
//! samples the offscreen snapshot inside the painted mount rect.
//!
//! ## Gating — never touches the maintainer's live session
//!
//! The test only runs when `HERDR_UI_LIVE_SESSION` names an isolated
//! herdr session already running (`herdr --session <name> server`) —
//! the same convention as `crates/herdr-ui/tests/pane/ops-live.rs`.
//! Without it the test returns immediately. The session socket,
//! `XDG_STATE_HOME` and `HERDR_T3_CONFIG_DIR` are redirected to temp
//! dirs before `ProductApp` starts its bridge.
//! Set `HERDR_UI_LIVE_EVIDENCE_DIR` to keep a candidate run's artifacts
//! separate from the committed evidence.
//!
//! Suggested driver (from the repo root, with the session already up):
//!
//! ```sh
//! herdr --session hox938live server &
//! HERDR_UI_LIVE_SESSION=hox938live cargo test -p ui-cpui --test terminal_live
//! ```
//!
//! For sustained repaint measurements, run the ignored
//! `live_terminal_repaint_profile` test with the same isolated session
//! admission and `--release -- --ignored`. Its report describes the
//! offscreen driver and is separate from native-window measurements.
//!
//! The ignored `live_terminal_process_recovery` test kills one offscreen
//! product process and starts a second against the same isolated herdr
//! fixture and client profile.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use cpui::{Context, Key, KeyCode, Mods, Offscreen, Shortcut};
use serde_json::{json, Value};
use ui_cpui::product_app::ProductApp;
use ui_cpui::story_app::cpui_theme;
use ui_cpui::terminal_host::{MountProbe, TerminalHost};

/* ------------------------------ env gate ------------------------------ */

struct LiveEnv {
    session: String,
    /// Temp dirs keeping bridge machine registry + UI persistence away
    /// from the developer's real config (endpoints.json probing and
    /// ui-state.json writes must not leak into the live profile).
    _state_home: PathBuf,
    _config_dir: PathBuf,
    _base: PathBuf,
}

impl Drop for LiveEnv {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self._base);
    }
}

fn live_env() -> Option<LiveEnv> {
    // Fail-closed admission (#1194): unset env → NOT_RUN skip; set but
    // refused (bad name, unmarked session, missing socket, ambient
    // HERDR_SOCKET mismatch) → panic, never a silent skip.
    let adm = match herdr_bridge::live_guard::admit_live_session("HERDR_UI_LIVE_SESSION") {
        Ok(Some(a)) => a,
        Ok(None) => return None,
        Err(e) => panic!("terminal_live: live-session admission refused: {e}"),
    };
    let base = std::env::temp_dir().join(format!("ui-cpui-live-{}", std::process::id()));
    let state_home = base.join("state");
    let config_dir = base.join("config");
    std::fs::create_dir_all(&state_home).ok()?;
    std::fs::create_dir_all(&config_dir).ok()?;
    // Read lazily by the bridge/persist paths when `ProductApp`'s first
    // `ui()` pass starts `BridgeHost` — set before constructing it.
    adm.pin_env();
    std::env::set_var("XDG_STATE_HOME", &state_home);
    std::env::set_var("HERDR_T3_CONFIG_DIR", &config_dir);
    Some(LiveEnv {
        session: adm.session,
        _state_home: state_home,
        _config_dir: config_dir,
        _base: base,
    })
}

/* --------------------------- herdr CLI -------------------------------- */

fn herdr_command(env: &LiveEnv, args: &[&str]) -> std::process::Output {
    Command::new("herdr")
        .arg("--session")
        .arg(&env.session)
        .args(args)
        .output()
        .expect("herdr CLI spawn failed")
}

fn herdr_json(env: &LiveEnv, args: &[&str]) -> Value {
    let out = herdr_command(env, args);
    let text = String::from_utf8_lossy(&out.stdout);
    let start = text.find('{').expect("herdr: no JSON in output");
    serde_json::from_str(&text[start..]).expect("herdr: JSON parse failed")
}

/// `herdr api snapshot` — the same server-side truth the corpus polls.
fn snapshot(env: &LiveEnv) -> Value {
    herdr_json(env, &["api", "snapshot"])
        .pointer("/result/snapshot")
        .cloned()
        .expect("snapshot missing /result/snapshot")
}

/// `herdr pane read <pane> --lines N` — the pane's visible+recent
/// terminal text as the server reports it.
fn pane_read(env: &LiveEnv, pane_id: &str, lines: usize) -> String {
    let out = Command::new("herdr")
        .arg("--session")
        .arg(&env.session)
        .args(["pane", "read", pane_id])
        .arg("--lines")
        .arg(lines.to_string())
        .output()
        .expect("herdr pane read spawn failed");
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// Server-authoritative scroll offset for the pane
/// (`panes[].scroll.offset_from_bottom` in the live snapshot).
fn pane_scroll_offset(env: &LiveEnv, pane_id: &str) -> Option<i64> {
    snapshot(env)
        .pointer("/panes")
        .and_then(Value::as_array)?
        .iter()
        .find(|p| p.get("pane_id").and_then(Value::as_str) == Some(pane_id))?
        .pointer("/scroll/offset_from_bottom")?
        .as_i64()
}

/* ------------------------------ rig ----------------------------------- */

const SCALE: f32 = 2.0;
const WIN_W: f32 = 1000.0;
const WIN_H: f32 = 700.0;
/// Real-time gap between driven frames — bridge IO (connect, snapshot,
/// attach subscribe, terminal_data) runs on hub worker threads, so the
/// test sleeps like a display would between frames.
const FRAME_GAP: Duration = Duration::from_millis(25);

struct Rig {
    ctx: Context,
    off: Offscreen,
    app: ProductApp,
    fonts: cpui::FontSet,
    frames: u64,
}

impl Rig {
    fn new() -> Self {
        let fonts = ui_cpui::tokens::product_fonts();
        let off = Offscreen::with_fonts(WIN_W, WIN_H, SCALE, &fonts).expect("offscreen");
        Rig {
            ctx: Context::new({
                let mut theme = cpui_theme(true);
                theme.motion = 0.0;
                theme
            }),
            off,
            app: ProductApp::with_fonts(fonts.clone()),
            fonts,
            frames: 0,
        }
    }

    /// One driven frame: optional injected input, then `ctx.frame`,
    /// then a real sleep so worker-thread IO can land.
    fn frame(&mut self, inject: Option<&dyn Fn(&mut cpui::Input)>) {
        if let Some(f) = inject {
            self.ctx.inject_input(|input| f(input));
        }
        self.ctx.frame(&mut self.off, &mut self.app);
        self.frames += 1;
        std::thread::sleep(FRAME_GAP);
    }

    fn pump(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(None);
        }
    }

    /// Pump until `pred` holds or the deadline passes. Returns whether
    /// the predicate was satisfied.
    fn pump_until(
        &mut self,
        secs: u64,
        what: &str,
        mut pred: impl FnMut(&mut Self) -> bool,
    ) -> bool {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            if pred(self) {
                return true;
            }
            if Instant::now() >= deadline {
                eprintln!("terminal_live: timed out waiting for {what} after {} frames", self.frames);
                return false;
            }
            self.frame(None);
        }
    }

    /// Probe the mount for `pane_key` — `None` until the pane renders.
    fn probe(&mut self, pane_key: &str) -> Option<MountProbe> {
        self.app.terminals_mut().probe(pane_key)
    }

    fn mounted_keys(&mut self) -> Vec<String> {
        self.app.terminals_mut().mounted_pane_keys()
    }

    /// `App::paint` dispatch count across all tags — proves the
    /// custom-tag paint path ran for the mount offscreen.
    fn paint_calls(&mut self) -> u64 {
        self.app.terminals_mut().paint_calls()
    }
}

/// Primary click at the pane mount's rect center — operator intent
/// that promotes an observe attach to writable and moves herdr focus
/// (issue #584 contract; the #1764 last-row legs rely on it).
fn click_pane_center(rig: &mut Rig, key: &str) {
    let Some((cx, cy)) = rig
        .probe(key)
        .and_then(|p| p.rect)
        .map(|r| (r.x + r.w / 2.0, r.y + r.h / 2.0))
    else {
        return;
    };
    rig.frame(Some(&|input: &mut cpui::Input| {
        input.pointer = Some((cx, cy));
        input.pressed = true;
        input.down = true;
    }));
    rig.frame(Some(&|input: &mut cpui::Input| {
        input.pointer = Some((cx, cy));
        input.released = true;
        input.down = false;
    }));
    rig.pump(10);
}

/* --------------------------- evidence record -------------------------- */

struct Check {
    name: &'static str,
    ok: bool,
    detail: Value,
}

impl Check {
    fn pass(name: &'static str, detail: Value) -> Self {
        Self {
            name,
            ok: true,
            detail,
        }
    }
    fn fail(name: &'static str, detail: Value) -> Self {
        Self {
            name,
            ok: false,
            detail,
        }
    }
}

fn outbox_types(probe: &MountProbe) -> Vec<String> {
    probe
        .outbox
        .iter()
        .filter_map(|f| f.get("type").and_then(Value::as_str).map(str::to_string))
        .collect()
}

/// Count `terminal_input` frames whose decoded payload contains
/// `needle` — wire-level proof typed bytes reached the attach stream.
fn input_frames_contain(probe: &MountProbe, needle: &str) -> usize {
    probe
        .outbox
        .iter()
        .filter(|f| f.get("type").and_then(Value::as_str) == Some("terminal_input"))
        .filter(|f| {
            f.get("data")
                .and_then(Value::as_str)
                .and_then(herdr_bridge::base64_decode)
                .is_some_and(|bytes| {
                    String::from_utf8_lossy(&bytes).contains(needle)
                })
        })
        .count()
}

fn paste_arrived_between_keys(probe: &MountProbe, marker: &str) -> bool {
    let paste = format!("\x1b[200~{marker}\x1b[201~");
    let frames: Vec<_> = probe
        .outbox
        .iter()
        .filter(|frame| frame["type"] == "terminal_input")
        .filter_map(|frame| frame["data"].as_str().and_then(herdr_bridge::base64_decode))
        .collect();
    frames.windows(3).any(|frames| {
        frames[0] == b"echo " && frames[1] == paste.as_bytes() && frames[2] == b"\r"
    })
}

/// Write the frame snapshot as PNG evidence (0xAARRGGBB → RGBA).
fn write_png(path: &PathBuf, pixels: &[u32], width: u32, height: u32) {
    let mut data = Vec::with_capacity(pixels.len() * 4);
    for px in pixels {
        let a = (*px >> 24) as u8;
        let r = (*px >> 16) as u8;
        let g = (*px >> 8) as u8;
        let b = *px as u8;
        data.extend_from_slice(&[r, g, b, a]);
    }
    let file = std::fs::File::create(path).expect("create png");
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    writer.write_image_data(&data).expect("png data");
}

fn evidence_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("HERDR_UI_LIVE_EVIDENCE_DIR").filter(|path| !path.is_empty()) {
        return PathBuf::from(path);
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/design/evidence/938-live")
}

// Compare the same glyphs on an interior row and the command line.
// Never derive the expected bottom edge from the host's own grid.
fn marker_bands(pixels: &[u32], width: u32) -> Vec<(usize, usize)> {
    let mut bands = Vec::new();
    let mut start = None;
    for (y, line) in pixels.chunks_exact(width as usize).enumerate() {
        let marker = line.iter().filter(|&&pixel| pixel & 0xffffff == 0xd71dae).count() >= 16;
        match (marker, start) {
            (true, None) => start = Some(y),
            (false, Some(top)) => {
                bands.push((top, y));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(top) = start {
        bands.push((top, pixels.len() / width as usize));
    }
    bands
}

/* ------------- last-row pixel oracle (issue #1764 audit) ------------- */
//
// The Neovim fixture paints WinBar (viewport row 0) and MsgArea (the
// bottom cmdline row, `rows - 1`) in #d71dae; the statusline between
// them (`rows - 2`) carries the `HXGRID:RxC` text. `marker_bands`
// finds the two color bands, but band *symmetry* alone cannot prove
// the last row rendered: both bands can lose equal amounts to a
// uniform clip, or shift together off their grid rows. The verdict
// below therefore checks, in device pixels:
//
//   - exactly two marker bands, the first anchored on row 0 and the
//     second on the LAST grid row, each at full `cell_h` height —
//     catches equal-amount clipping and position shifts;
//   - glyph "ink" (pixels differing from the row's dominant
//     background) in the statusline and cmdline rows — proves text
//     actually painted, not just band rectangles;
//   - the engine cursor cell (from the mount probe, independent of
//     the pixel scan) holds a solid cursor-colored region sized for
//     its style — proves the cursor on the final row painted inside
//     the grid.
//
// All expectations come from the measured grid + mount rect, never
// from the host's own layout claims.

/// Band-edge tolerance in device px — adjacent logical edges round to
/// device pixels differently by ~1px.
const EDGE_TOL_PX: f64 = 2.5;
/// Minimum non-background pixels required in the statusline/cmdline
/// row bands — `HXGRID:`/`HXROW…` glyphs produce hundreds.
const ROW_INK_MIN: u64 = 24;
/// Cursor cell: the dominant color that is neither the row background
/// nor the row's text color must cover this FRACTION of the cell —
/// per cursor style below (block fills the cell, bar/underline paint
/// a ~12% strip, hollow strokes the border).
/// Channel-sum distance treated as "different color".
const COLOR_DIST_MIN: u32 = 48;

/// Device-px geometry of the painted grid. The surface origin is the
/// mount rect's top-left; `rows * cell_h` can leave sub-cell slack at
/// the element's bottom edge, so the last row's bottom is
/// `y + rows * cell_h`, not the rect bottom.
struct GridGeom {
    x: f64,
    y: f64,
    cell_w: f64,
    cell_h: f64,
    cols: u32,
    rows: u32,
}

fn grid_geom(probe: &MountProbe) -> Option<GridGeom> {
    let r = probe.rect?;
    let m = probe.metrics?;
    Some(GridGeom {
        x: f64::from(r.x) * f64::from(SCALE),
        y: f64::from(r.y) * f64::from(SCALE),
        cell_w: m.cell_w * f64::from(SCALE),
        cell_h: m.cell_h * f64::from(SCALE),
        cols: m.cols,
        rows: m.rows,
    })
}

fn color_dist(a: u32, b: u32) -> u32 {
    let chan = |px: u32, s: u32| ((px >> s) & 0xff) as i64;
    let d = |s: u32| (chan(a, s) - chan(b, s)).abs();
    (d(16) + d(8) + d(0)) as u32
}

/// Fractional device-px rect `[x0,y0,x1,y1)`.
#[derive(Clone, Copy)]
struct PxRect {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

/// Iterate the integer device pixels covering `rect`, clipped to the
/// snapshot; the callback gets `(x, y, rgb)` in device px.
fn for_each_px(
    pixels: &[u32],
    width: u32,
    height: u32,
    rect: PxRect,
    mut f: impl FnMut(u32, u32, u32),
) {
    let (w, h) = (width as i64, height as i64);
    for y in (rect.y0.floor() as i64).max(0)..(rect.y1.ceil() as i64).min(h) {
        for x in (rect.x0.floor() as i64).max(0)..(rect.x1.ceil() as i64).min(w) {
            f(x as u32, y as u32, pixels[y as usize * width as usize + x as usize] & 0xffffff);
        }
    }
}

/// `(ink_px, bg_rgb, fg_rgb)` for one grid row: `bg` is the row's
/// dominant exact color, `fg` the dominant color at COLOR_DIST_MIN
/// from it, `ink` the count of pixels at that distance (glyph/text
/// coverage — band rectangles alone score ~0). `skip_x` excludes a
/// device-px x-range from both histograms — the cursor check passes
/// the cursor cell so a large cursor fill cannot become the row's
/// "text" color and mask itself.
fn row_ink(
    pixels: &[u32],
    width: u32,
    height: u32,
    geom: &GridGeom,
    row: u32,
    skip_x: Option<(f64, f64)>,
) -> (u64, u32, u32) {
    let y0 = geom.y + f64::from(row) * geom.cell_h;
    let y1 = y0 + geom.cell_h;
    let x0 = geom.x;
    let x1 = geom.x + f64::from(geom.cols) * geom.cell_w;
    let rect = PxRect { x0, y0, x1, y1 };
    let mut hist = std::collections::HashMap::<u32, u64>::new();
    for_each_px(pixels, width, height, rect, |x, _, px| {
        if skip_x.is_some_and(|(a, b)| f64::from(x) >= a && f64::from(x) < b) {
            return;
        }
        *hist.entry(px).or_default() += 1;
    });
    let bg = hist
        .iter()
        .max_by_key(|(_, n)| *n)
        .map(|(c, _)| *c)
        .unwrap_or(0);
    let mut ink = 0u64;
    let mut fg_hist = std::collections::HashMap::<u32, u64>::new();
    for_each_px(pixels, width, height, rect, |x, _, px| {
        if skip_x.is_some_and(|(a, b)| f64::from(x) >= a && f64::from(x) < b) {
            return;
        }
        if color_dist(px, bg) > COLOR_DIST_MIN {
            ink += 1;
            *fg_hist.entry(px).or_default() += 1;
        }
    });
    let fg = fg_hist
        .iter()
        .max_by_key(|(_, n)| *n)
        .map(|(c, _)| *c)
        .unwrap_or(0);
    (ink, bg, fg)
}

/// `(top_y, marker_rows)` for grid `row`: image rows inside the row's
/// y-band (clipped to the snapshot) that hold a marker-colored run
/// within the row's x-extent. The observe leg uses this on row 0 —
/// herdr renders an observe client's announced grid as a TOP crop of
/// the pane screen (`render_terminal_virtual` walks the viewport
/// top-down), so WinBar (screen row 0) is the one marker band every
/// observer sees regardless of announced height, while the MsgArea
/// cmdline band is legitimately absent whenever the announced grid is
/// shorter than the PTY grid.
fn band_marker_rows(
    pixels: &[u32],
    width: u32,
    height: u32,
    geom: &GridGeom,
    row: u32,
) -> (Option<u32>, usize) {
    let y0 = (geom.y + f64::from(row) * geom.cell_h).floor().max(0.0) as u32;
    let y1 = (geom.y + (f64::from(row) + 1.0) * geom.cell_h)
        .ceil()
        .min(f64::from(height)) as u32;
    let x0 = geom.x.floor().max(0.0) as u32;
    let x1 = (geom.x + f64::from(geom.cols) * geom.cell_w)
        .ceil()
        .min(f64::from(width)) as u32;
    let mut top = None;
    let mut rows = 0usize;
    for y in y0..y1.min(height) {
        let line = &pixels[y as usize * width as usize..(y as usize + 1) * width as usize];
        let marker = line[x0.min(width) as usize..x1.min(width) as usize]
            .iter()
            .filter(|&&px| px & 0xffffff == 0xd71dae)
            .count()
            >= 16;
        if marker {
            top.get_or_insert(y);
            rows += 1;
        }
    }
    (top, rows)
}

struct LastRowVerdict {
    ok: bool,
    problems: Vec<String>,
    bands: Vec<(usize, usize)>,
    statusline_ink: u64,
    cmdline_ink: u64,
    cursor: Option<(u16, u16, terminal_core::CursorStyle)>,
    cursor_ink: u64,
}

/// Judge one offscreen snapshot against the expected Neovim layout:
/// marker band on row 0 (WinBar) and on row `rows - 1` (MsgArea
/// cmdline), glyph ink on rows `rows - 2`/`rows - 1`, and cursor
/// pixels in the engine-reported cursor cell when `require_cursor`.
fn last_row_verdict(
    pixels: &[u32],
    width: u32,
    height: u32,
    geom: &GridGeom,
    cursor: Option<(u16, u16, terminal_core::CursorStyle)>,
    require_cursor: bool,
) -> LastRowVerdict {
    let mut problems = Vec::new();
    let bands = marker_bands(pixels, width);
    let rows = geom.rows.max(1);
    let expected_rows = [0u32, rows - 1];
    if bands.len() != 2 {
        problems.push(format!("expected 2 marker bands, found {}", bands.len()));
    } else {
        for (i, (&(top, bottom), &row)) in bands.iter().zip(expected_rows.iter()).enumerate() {
            let name = ["winbar", "cmdline"][i];
            let exp_top = geom.y + f64::from(row) * geom.cell_h;
            let exp_bot = exp_top + geom.cell_h;
            let (t, b) = (top as f64, bottom as f64);
            if (t - exp_top).abs() > EDGE_TOL_PX {
                problems.push(format!(
                    "{name} band top {top} vs row {row} edge {exp_top:.1}"
                ));
            }
            if (b - exp_bot).abs() > EDGE_TOL_PX {
                problems.push(format!(
                    "{name} band bottom {bottom} vs row {row} edge {exp_bot:.1}"
                ));
            }
            if (b - t - geom.cell_h).abs() > EDGE_TOL_PX {
                problems.push(format!(
                    "{name} band height {:.1}px vs cell_h {:.1}px",
                    b - t,
                    geom.cell_h
                ));
            }
        }
    }
    // The cursor cell's x-extent is excluded from the cmdline row's
    // color histograms — a large cursor fill would otherwise become
    // the row's dominant "text" color and be filtered out of its own
    // pixel check (a short `:HX…` cmdline loses to a block cursor).
    let cursor_skip_x = match cursor {
        Some((row, col, _)) if row as u32 == rows - 1 => {
            let cx = geom.x + f64::from(col) * geom.cell_w;
            Some((cx, cx + geom.cell_w))
        }
        _ => None,
    };
    // Glyph ink on the statusline (HXGRID text) and cmdline rows.
    let (statusline_ink, _, _) = if rows >= 3 {
        row_ink(pixels, width, height, geom, rows - 2, None)
    } else {
        (0, 0, 0)
    };
    let (cmdline_ink, cmd_bg, cmd_fg) =
        row_ink(pixels, width, height, geom, rows - 1, cursor_skip_x);
    if statusline_ink < ROW_INK_MIN {
        problems.push(format!("statusline row ink {statusline_ink} < {ROW_INK_MIN}"));
    }
    if cmdline_ink < ROW_INK_MIN {
        problems.push(format!("cmdline row ink {cmdline_ink} < {ROW_INK_MIN}"));
    }
    // Cursor: engine says where it is; pixels must show it. The
    // dominant cell color that is neither the row background nor the
    // row's text color is the cursor fill (block/bar/underline/hollow
    // all paint one uniform color).
    let mut cursor_ink = 0u64;
    match cursor {
        Some((row, col, style)) => {
            if row as u32 != rows - 1 {
                problems.push(format!(
                    "cursor on row {row}, expected last row {}",
                    rows - 1
                ));
            }
            if col as u32 >= geom.cols {
                problems.push(format!("cursor col {col} outside {} cols", geom.cols));
            }
            let cx = geom.x + f64::from(col) * geom.cell_w;
            let cy = geom.y + f64::from(row) * geom.cell_h;
            let (x1, y1) = (cx + geom.cell_w, cy + geom.cell_h);
            if x1 > width as f64 + EDGE_TOL_PX || y1 > height as f64 + EDGE_TOL_PX {
                problems.push(format!(
                    "cursor cell ({col},{row}) rect outside snapshot {width}x{height}"
                ));
            } else {
                let mut hist = std::collections::HashMap::<u32, u64>::new();
                let cell_rect = PxRect { x0: cx, y0: cy, x1, y1 };
                for_each_px(pixels, width, height, cell_rect, |_, _, px| {
                    *hist.entry(px).or_default() += 1;
                });
                let cell_px = ((x1 - cx) * (y1 - cy)).max(1.0) as u64;
                let best = hist
                    .iter()
                    .filter(|(c, _)| {
                        color_dist(**c, cmd_bg) > COLOR_DIST_MIN
                            && color_dist(**c, cmd_fg) > COLOR_DIST_MIN
                    })
                    .max_by_key(|(_, n)| *n)
                    .map(|(c, n)| (*c, *n));
                cursor_ink = best.map(|(_, n)| n).unwrap_or(0);
                // Coverage floor per cursor style: a block fill owns
                // nearly the whole cell, bar/underline paint a ~12%
                // strip and hollow strokes the border — all well above
                // anti-aliased fringe noise but below dense-glyph text.
                let min_frac = match style {
                    terminal_core::CursorStyle::Block => 0.30,
                    terminal_core::CursorStyle::Bar
                    | terminal_core::CursorStyle::Underline => 0.05,
                    terminal_core::CursorStyle::Hollow => 0.04,
                };
                let need = ((cell_px as f64) * min_frac).ceil() as u64;
                if cursor_ink < need.max(1) {
                    problems.push(format!(
                        "cursor cell ({style:?}) ink {cursor_ink}px below {need}px \
                         (cell {cell_px}px)"
                    ));
                }
            }
        }
        None if require_cursor => {
            problems.push("no painted cursor cell reported".to_string());
        }
        None => {}
    }
    LastRowVerdict {
        ok: problems.is_empty(),
        problems,
        bands,
        statusline_ink,
        cmdline_ink,
        cursor,
        cursor_ink,
    }
}

#[test]
fn last_row_oracle_rejects_missing_and_clipped_paint() {
    // 8 cols x 4 rows, 8x8 px cells: row 0 = WinBar band, row 3 =
    // MsgArea band, row 2 = statusline text, cursor block on row 3.
    let (w, h) = (64u32, 32u32);
    let geom = GridGeom {
        x: 0.0,
        y: 0.0,
        cell_w: 8.0,
        cell_h: 8.0,
        cols: 8,
        rows: 4,
    };
    let mut frame = vec![0u32; (w * h) as usize];
    let put = |frame: &mut [u32], x: usize, y: usize, rgb: u32| {
        frame[y * w as usize + x] = 0xff00_0000 | rgb;
    };
    for y in 0..8 {
        for x in 0..w as usize {
            put(&mut frame, x, y, 0xd71dae); // WinBar row 0
            put(&mut frame, x, 24 + y, 0xd71dae); // MsgArea row 3
        }
    }
    for x in 8..56 {
        for y in 16..24 {
            put(&mut frame, x, y, 0xeeeeee); // statusline ink
        }
    }
    for x in 40..48 {
        for y in 24..32 {
            put(&mut frame, x, y, 0xb4cbff); // cursor block col 5, row 3
        }
    }
    // Cmdline glyph ink — without it the cursor fill is the row's only
    // non-background color and the oracle cannot tell it from text.
    for x in 0..32 {
        for y in 26..30 {
            put(&mut frame, x, y, 0xeeeeee);
        }
    }
    let cursor = Some((3u16, 5u16, terminal_core::CursorStyle::Block));
    let good = last_row_verdict(&frame, w, h, &geom, cursor, true);
    assert!(good.ok, "{:?}", good.problems);
    // Missing bottom band.
    let mut clipped = frame.clone();
    for y in 24..32 {
        for x in 0..w as usize {
            clipped[y * w as usize + x] = 0;
        }
    }
    assert!(!last_row_verdict(&clipped, w, h, &geom, cursor, true).ok);
    // Equal-amount clip: both bands shrink to 5px, centered — heights
    // still "match" each other but neither covers its cell.
    let mut equal_clip = vec![0u32; (w * h) as usize];
    for y in 1..6 {
        for x in 0..w as usize {
            put(&mut equal_clip, x, y, 0xd71dae);
            put(&mut equal_clip, x, 26 + y, 0xd71dae);
        }
    }
    for x in 8..56 {
        for y in 16..24 {
            put(&mut equal_clip, x, y, 0xeeeeee);
        }
    }
    for x in 40..48 {
        for y in 24..32 {
            put(&mut equal_clip, x, y, 0xb4cbff);
        }
    }
    assert!(!last_row_verdict(&equal_clip, w, h, &geom, cursor, true).ok);
    // Position shift: bottom band intact height but moved up 3px.
    let mut shifted = frame.clone();
    for y in 24..32 {
        for x in 0..w as usize {
            shifted[y * w as usize + x] = 0;
        }
    }
    for y in 21..29 {
        for x in 0..w as usize {
            put(&mut shifted, x, y, 0xd71dae);
        }
    }
    assert!(!last_row_verdict(&shifted, w, h, &geom, cursor, true).ok);
    // No glyph ink on the statusline/cmdline rows.
    let mut blank = frame.clone();
    for y in 16..32 {
        for x in 0..w as usize {
            if blank[y * w as usize + x] & 0xffffff != 0xd71dae {
                blank[y * w as usize + x] = 0xffd71dae;
            }
        }
    }
    // restore cursor block (it sits inside the blanked cmdline band)
    for x in 40..48 {
        for y in 24..32 {
            put(&mut blank, x, y, 0xb4cbff);
        }
    }
    assert!(!last_row_verdict(&blank, w, h, &geom, cursor, true).ok);
    // Cursor reported but its cell holds no cursor color.
    assert!(!last_row_verdict(&frame, w, h, &geom, Some((3, 1, terminal_core::CursorStyle::Block)), true).ok);
    // Cursor required but blinked off.
    assert!(!last_row_verdict(&frame, w, h, &geom, None, true).ok);
}

#[test]
#[ignore = "requires an isolated herdr fixture, Neovim and a dedicated evidence directory"]
fn live_terminal_last_row() {
    let env = live_env().expect("isolated HERDR_UI_LIVE_SESSION required");
    let dir = std::env::var_os("HERDR_UI_LIVE_EVIDENCE_DIR")
        .filter(|path| !path.is_empty()).map(PathBuf::from).expect("evidence directory required");
    std::fs::create_dir_all(&dir).unwrap();
    let created = herdr_json(&env, &["workspace", "create", "--label", "last-row", "--no-focus"]);
    let ws = created.pointer("/result/workspace/workspace_id").and_then(Value::as_str).unwrap();
    let pane = created.pointer("/result/root_pane/pane_id").and_then(Value::as_str).unwrap();
    let key = format!("local\u{1f}{pane}");
    let mut rig = Rig::new();
    rig.app.router_mut().navigate(&ui_cpui::router::Router::workspace_hash("local", ws));
    assert!(rig.pump_until(45, "last-row fixture attach", |rig| {
        rig.probe(&key).is_some_and(|p| p.subscribed && p.focused)
    }));
    // A primary click on the pane frame is operator intent (TS parity,
    // #1764): it promotes the attach and resizes the PTY to the client
    // grid. Without it the pane legitimately stays observe-sized and
    // the TUI/client grids can never agree.
    click_pane_center(&mut rig, &key);
    // A real TUI reports its own rows and columns. Its top winbar and
    // bottom command area share one distinctive background color.
    let command = concat!(
        "nvim -u NONE -i NONE -n --noplugin ",
        "-c \"set termguicolors laststatus=2 noshowcmd noruler cmdheight=1\" ",
        "-c \"highlight WinBar guibg=#d71dae guifg=#ffffff\" ",
        "-c \"highlight MsgArea guibg=#d71dae guifg=#ffffff\" ",
        "-c \"set winbar=HXTOP_gypq\" ",
        "-c \"set statusline=HXGRID:%{&lines}x%{&columns}\""
    );
    assert!(herdr_command(&env, &["pane", "run", pane, command]).status.success());
    // Neovim may block on its colour-query prompt before drawing the
    // shell — same fixture flow as quality/terminal-parity/tasks.ts.
    std::thread::sleep(Duration::from_millis(2500));
    let _ = herdr_command(&env, &["pane", "send-keys", pane, "Enter"]);
    rig.pump(10);
    let grid = |env: &LiveEnv| {
        let screen = pane_read(env, pane, 120);
        screen.lines().filter_map(|line| line.trim().strip_prefix("HXGRID:"))
            .find_map(|text| {
                let (rows, cols) = text.split_once('x')?;
                Some((rows.parse::<u32>().ok()?, cols.trim().parse::<u32>().ok()?))
            })
    };
    if !rig.pump_until(30, "Neovim status line", |_| grid(&env).is_some()) {
        eprintln!("last-row: pane tail\n{}", pane_read(&env, pane, 40));
        panic!("Neovim status line never appeared");
    }
    // One last-row verdict per leg: type a fresh cmdline marker (a
    // promoting click can move the Neovim cursor off the cmdline, and
    // `:…` always lands it back on the bottom row), wait for the
    // engine cursor to be painted (blink-phase safe), then judge the
    // snapshot against the measured grid — never the host's claims.
    let check_last_row = |rig: &mut Rig, key: &str, tag: &str, typed: &str| -> LastRowVerdict {
        rig.frame(Some(&|input| input.text.push_str(typed)));
        assert!(
            rig.pump_until(8, &format!("last-row edit echoed ({tag})"), |_| {
                pane_read(&env, pane, 6).contains(typed)
            }),
            "{tag}: edit never echoed by Neovim"
        );
        rig.pump(4);
        rig.pump_until(10, &format!("painted cursor ({tag})"), |rig| {
            rig.probe(key).is_some_and(|p| p.cursor.is_some())
        });
        let probe = rig.probe(key).expect("mount probe after cursor wait");
        let geom = grid_geom(&probe).expect("mount rect+metrics for oracle");
        let cursor = probe.cursor;
        let writable = probe.writable;
        let snap = rig.off.snapshot();
        write_png(
            &dir.join(format!("last-row-{tag}.png")),
            &snap.pixels,
            snap.width,
            snap.height,
        );
        let verdict = last_row_verdict(&snap.pixels, snap.width, snap.height, &geom, cursor, true);
        eprintln!(
            "last-row[{tag}]: frame={} viewport={}x{} grid={}x{} writable={} bands={:?} \
             ink=({},{}) cursor={:?} cursor_ink={} ok={}",
            rig.frames, snap.width, snap.height, geom.cols, geom.rows, writable,
            verdict.bands, verdict.statusline_ink, verdict.cmdline_ink,
            verdict.cursor, verdict.cursor_ink, verdict.ok,
        );
        verdict
    };
    let grid_agrees = |rig: &mut Rig, key: &str| {
        let Some((rows, cols)) = grid(&env) else { return false };
        rig.probe(key).and_then(|p| p.metrics).is_some_and(|m| (m.rows, m.cols) == (rows, cols))
    };
    for (step, (w, h)) in [(1000.0, 700.0), (809.0, 493.5), (1051.0, 749.0)].into_iter().enumerate() {
        if step != 0 {
            rig.off = Offscreen::with_fonts(w, h, SCALE, &rig.fonts).unwrap();
        }
        rig.pump(4);
        if !rig.pump_until(15, "TUI and client resize agreement", |rig| grid_agrees(rig, &key)) {
            let tui = grid(&env);
            let client = rig.probe(&key).and_then(|p| p.metrics).map(|m| (m.rows, m.cols));
            eprintln!("last-row step {step}: tui={tui:?} client={client:?} tail\n{}", pane_read(&env, pane, 20));
            panic!("TUI and client grid never agreed");
        }
        // The command line is the bottom row: text must reach it and be
        // echoed by the TUI for the edit to count as last-row input.
        let verdict = check_last_row(&mut rig, &key, &format!("step{step}"), &format!(":HXROW{step}"));
        assert!(verdict.ok, "step {step}: {:?}", verdict.problems);
    }

    /* Re-attach leg (issue #1764 audit): leaving the workspace unmounts
       the pane — the writable attach detaches and its resize lock
       releases — and returning subscribes a fresh AttachTerminal. The
       PTY keeps running; the last row must render again once the new
       attach resizes to the client grid. */
    // `#/` still resolves to a workspace route and Settings may keep
    // the canvas mounted — a different workspace is the guaranteed
    // pane-free route for THIS pane.
    let away = herdr_json(&env, &["workspace", "create", "--label", "last-row-away", "--no-focus"])
        .pointer("/result/workspace/workspace_id")
        .and_then(Value::as_str)
        .expect("away workspace")
        .to_owned();
    rig.app.router_mut()
        .navigate(&ui_cpui::router::Router::workspace_hash("local", &away));
    // Mounts are demand-driven: leaving the route unsubscribes the
    // attach (Detach releases the writable link + resize lock) but the
    // mount record itself stays for fast revisit — `subscribed`, not
    // probe presence, is the detach signal.
    assert!(
        rig.pump_until(15, "pane detach on navigate away", |rig| {
            rig.probe(&key).is_some_and(|p| !p.subscribed)
        }),
        "pane stayed subscribed after leaving the workspace"
    );
    rig.app.router_mut()
        .navigate(&ui_cpui::router::Router::workspace_hash("local", ws));
    assert!(
        rig.pump_until(20, "re-attach after navigate back", |rig| {
            rig.probe(&key).is_some_and(|p| p.subscribed)
        }),
        "pane never re-subscribed after navigate back"
    );
    click_pane_center(&mut rig, &key);
    assert!(
        rig.pump_until(15, "re-attach grid agreement", |rig| grid_agrees(rig, &key)),
        "re-attach: TUI and client grid never agreed"
    );
    let verdict = check_last_row(&mut rig, &key, "reattach", ":HXREA");
    assert!(verdict.ok, "reattach: {:?}", verdict.problems);

    /* Split leg (issue #1764 audit + observe contract): a second pane
       mounts beside the Neovim pane. Promoting it moves herdr focus
       and the operator role, so the Neovim pane demotes to
       ObserveTerminal — the read-only contract
       (docs/migration/contracts/terminal/noninterference.md): it keeps
       streaming the TOP crop of its screen at its announced size and
       must NOT resize the PTY. WinBar (screen row 0) is the one band
       every observer sees; HXGRID proves the PTY size never moved.
       Input/mouse/scroll dropping for observe links is enforced in the
       bridge and covered by web/server/bridge/core.test.ts
       "multi-client non-interference (#572)" — this leg verifies the
       rendered-stream half of the contract. */
    let pty_grid_before = grid(&env).expect("HXGRID before split");
    let split = herdr_json(&env, &["pane", "split", pane, "--direction", "right"]);
    let pane2 = split
        .pointer("/result/pane/pane_id")
        .or_else(|| split.pointer("/result/pane_id"))
        .and_then(Value::as_str)
        .expect("split pane ID")
        .to_owned();
    let key2 = TerminalHost::pane_key("local", &pane2);
    if !rig.pump_until(30, "split panes mounted", |rig| {
        rig.probe(&key).is_some_and(|p| p.subscribed)
            && rig.probe(&key2).is_some_and(|p| p.subscribed)
    }) {
        eprintln!(
            "last-row: split mount state keys={:?} p1={:?} p2={:?}",
            rig.mounted_keys(),
            rig.probe(&key).map(|p| (p.subscribed, p.metrics.map(|m| (m.cols, m.rows)))),
            rig.probe(&key2).map(|p| (p.subscribed, p.metrics.map(|m| (m.cols, m.rows)))),
        );
        panic!("split panes never mounted");
    }
    click_pane_center(&mut rig, &key2);
    assert!(
        rig.pump_until(15, "Neovim pane demoted to observe", |rig| {
            rig.probe(&key).is_some_and(|p| !p.writable)
        }),
        "Neovim pane never demoted to observe after the split"
    );
    rig.pump(10); // let observe frames and any stray resizes land
    /* The PTY follows herdr's pane layout, not the observer's
       announced grid: the split re-grids the pane once the writable
       resize lock releases on demotion (97 -> ~46 cols here) — that is
       ADR-0010 layout authority, not observe interference. The
       non-interference contract is narrower: while observing, the
       client's announced size must never move the PTY, so resizing
       the WINDOW (new announced grid, unchanged herdr layout) must
       leave HXGRID untouched. */
    let pty_grid_observe = grid(&env).expect("HXGRID after observe settle");
    eprintln!("last-row[observe]: pty grid after demote = {pty_grid_observe:?} (was {pty_grid_before:?} pre-split)");
    let pre_cols = rig.probe(&key).and_then(|p| p.metrics).map(|m| m.cols);
    rig.off = Offscreen::with_fonts(900.0, 620.0, SCALE, &rig.fonts).unwrap();
    assert!(
        rig.pump_until(10, "observe grid resize", |rig| {
            rig.probe(&key)
                .and_then(|p| p.metrics)
                .is_some_and(|m| Some(m.cols) != pre_cols)
        }),
        "observer grid never followed the window resize"
    );
    rig.pump(5);
    let pty_grid_resized = grid(&env).expect("HXGRID after observe window resize");
    assert_eq!(
        pty_grid_observe, pty_grid_resized,
        "observe attach moved the PTY on window resize: \
         {pty_grid_observe:?} -> {pty_grid_resized:?}"
    );
    // Stream proof: the WinBar row reaches the observer's row 0 even
    // though the announced grid is a top crop of the PTY screen.
    let op = rig.probe(&key).expect("observe probe");
    assert!(
        op.visible_text.contains("HXTOP")
            || op.visible_rows.iter().any(|(_, t)| t.contains("HXTOP")),
        "observe stream lost the WinBar row: {:?}",
        op.visible_rows.iter().take(3).collect::<Vec<_>>()
    );
    let ogeom = grid_geom(&op).expect("observe probe rect+metrics");
    let snap = rig.off.snapshot();
    write_png(&dir.join("last-row-observe.png"), &snap.pixels, snap.width, snap.height);
    let (top, band_rows) = band_marker_rows(&snap.pixels, snap.width, snap.height, &ogeom, 0);
    eprintln!(
        "last-row[observe]: writable={} grid={}x{} pty={pty_grid_resized:?} \
         band_top={top:?} band_rows={band_rows} cell_h={}",
        op.writable, ogeom.cols, ogeom.rows, ogeom.cell_h,
    );
    assert!(
        top.is_some_and(|t| (f64::from(t) - ogeom.y).abs() <= EDGE_TOL_PX)
            && band_rows >= (ogeom.cell_h * 0.6) as usize,
        "observe WinBar band missing/misplaced: top={top:?} rows={band_rows} cell_h={}",
        ogeom.cell_h
    );

    /* Re-promote the Neovim pane at the split grid: operator intent
       flips it back to writable, the PTY resizes to the smaller mount
       and the FULL last-row verdict applies again — the
       split/viewport-area-change leg for the bottom row. */
    click_pane_center(&mut rig, &key);
    assert!(
        rig.pump_until(15, "Neovim pane re-promoted", |rig| {
            rig.probe(&key).is_some_and(|p| p.writable)
        }),
        "Neovim pane never re-promoted to writable"
    );
    assert!(
        rig.pump_until(15, "split-grid TUI/client agreement", |rig| grid_agrees(rig, &key)),
        "split: TUI and client grid never agreed"
    );
    let verdict = check_last_row(&mut rig, &key, "split", ":HXSP1");
    assert!(verdict.ok, "split: {:?}", verdict.problems);
}

/// Run the real product and PTY path without creating a native window.
#[test]
#[ignore = "requires an isolated herdr fixture and runs a sustained workload"]
fn live_terminal_repaint_profile() {
    let env = live_env().expect("set HERDR_UI_LIVE_SESSION to a running isolated fixture");
    let created = herdr_json(
        &env,
        &["workspace", "create", "--label", "cpui-repaint-profile", "--no-focus"],
    );
    let workspace = created["result"]["workspace"]["workspace_id"].as_str().expect("workspace");
    let root = created["result"]["root_pane"]["pane_id"].as_str().expect("root pane");
    let mut panes = vec![root.to_owned()];
    for direction in ["right", "down"] {
        let split = herdr_json(&env, &["pane", "split", root, "--direction", direction]);
        let pane = split
            .pointer("/result/pane/pane_id")
            .or_else(|| split.pointer("/result/pane_id"))
            .and_then(Value::as_str)
            .expect("split pane ID");
        assert!(!panes.iter().any(|known| known == pane), "duplicate split pane");
        panes.push(pane.to_owned());
    }

    let mut rig = Rig::new();
    rig.app.router_mut().navigate(&ui_cpui::router::Router::workspace_hash("local", workspace));
    let keys: Vec<_> = panes.iter().map(|pane| TerminalHost::pane_key("local", pane)).collect();
    assert!(rig.pump_until(20, "all three panes to receive PTY data", |rig| {
        keys.iter().all(|key| rig.probe(key).is_some_and(|p| !p.data_log.is_empty()))
    }));

    let idle = repaint_leg(&mut rig, Duration::from_secs(10));
    // Bounded output in each pane: a numbered 80-byte record plus a line ending every 25 ms.
    // The warm-up and sample window both fit inside the stream.
    let command = if cfg!(windows) {
        "1..800 | ForEach-Object { Write-Output (('HXPERF{0:D4}' -f $_).PadRight(80, 'x')); Start-Sleep -Milliseconds 25 }"
    } else {
        "i=1; while [ \"$i\" -le 800 ]; do printf 'HXPERF%04d%70s\\n' \"$i\" x; i=$((i+1)); sleep 0.025; done"
    };
    for pane in &panes {
        let result = herdr_command(&env, &["pane", "run", pane, command]);
        assert!(result.status.success(), "pane run: {}", String::from_utf8_lossy(&result.stderr));
    }
    assert!(rig.pump_until(5, "numbered output in each visible pane", |rig| {
        keys.iter().all(|key| rig.probe(key).is_some_and(|p| p.visible_text.contains("HXPERF000")))
    }));
    let loaded = repaint_leg(&mut rig, Duration::from_secs(10));
    let report = json!({
        "schema": "hoxay/cpui-offscreen-repaint-v1",
        "commit": git_sha(),
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "debug_assertions": cfg!(debug_assertions),
        "viewport": { "width": WIN_W, "height": WIN_H, "scale": SCALE },
        "pane_count": panes.len(),
        "workload": { "record_bytes": 80, "sleep_ms": 25, "limit_per_pane": 800 },
        "legs": { "idle": idle, "loaded": loaded },
    });
    let dir = evidence_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("terminal-repaint-profile.json");
    std::fs::write(&path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    eprintln!("repaint profile: {}", path.display());

    let close = herdr_command(&env, &["workspace", "close", workspace]);
    assert!(close.status.success(), "workspace close: {}", String::from_utf8_lossy(&close.stderr));
    assert!(loaded["terminal_bytes"].as_u64().unwrap() > idle["terminal_bytes"].as_u64().unwrap());
    assert!(loaded["frames_with_terminal_paint"].as_u64().unwrap() > 0);
}

fn repaint_leg(rig: &mut Rig, duration: Duration) -> Value {
    use terminal_render::os_mem::{process_cpu_time_ms, process_rss_bytes};

    let period = Duration::from_nanos(1_000_000_000u64.div_ceil(60));
    let start = Instant::now();
    let cpu_before = process_cpu_time_ms();
    let bytes_before = rig.app.forensics().lock().unwrap().perf_snapshot().delivery_bytes_total;
    let mut rss_peak = process_rss_bytes();
    let mut next_resource_sample = start + Duration::from_secs(1);
    let mut next_frame = start;
    let mut frame_ms = Vec::new();
    let mut terminal_frame_ms = Vec::new();
    let mut missed_slots = 0;
    while next_frame < start + duration {
        std::thread::sleep(next_frame.saturating_duration_since(Instant::now()));
        let paints = rig.paint_calls();
        let frame_start = Instant::now();
        rig.ctx.frame(&mut rig.off, &mut rig.app);
        let ms = frame_start.elapsed().as_secs_f64() * 1000.0;
        frame_ms.push(ms);
        if rig.paint_calls() > paints {
            terminal_frame_ms.push(ms);
        }
        let now = Instant::now();
        if now >= next_resource_sample {
            rss_peak = rss_peak.max(process_rss_bytes());
            next_resource_sample += Duration::from_secs(1);
        }
        next_frame += period;
        while next_frame < now && next_frame < start + duration {
            next_frame += period;
            missed_slots += 1;
        }
    }
    let elapsed = start.elapsed();
    let cpu_ms = process_cpu_time_ms().zip(cpu_before).map(|(end, start)| end - start);
    let bytes_after = rig.app.forensics().lock().unwrap().perf_snapshot().delivery_bytes_total;
    json!({
        "elapsed_ms": elapsed.as_millis(),
        "frames": frame_ms.len(),
        "frames_with_terminal_paint": terminal_frame_ms.len(),
        "missed_60hz_slots": missed_slots,
        "frame_ms": repaint_percentiles(&mut frame_ms),
        "terminal_frame_ms": repaint_percentiles(&mut terminal_frame_ms),
        "cpu_ms": cpu_ms,
        "cpu_percent_one_core": cpu_ms.map(|ms| ms as f64 / elapsed.as_secs_f64() / 10.0),
        "sampled_rss_peak_bytes": rss_peak,
        "terminal_bytes": bytes_after - bytes_before,
    })
}

fn repaint_percentiles(samples: &mut [f64]) -> Value {
    if samples.is_empty() {
        return Value::Null;
    }
    samples.sort_by(f64::total_cmp);
    let percentile = |percent: usize| samples[(samples.len() * percent).div_ceil(100) - 1];
    json!({ "p50": percentile(50), "p95": percentile(95), "p99": percentile(99) })
}

/* -------------------------- process recovery -------------------------- */

const RECOVERY_PANE_ENV: &str = "HERDR_UI_RECOVERY_CHILD_PANE";
const RECOVERY_READY_ENV: &str = "HERDR_UI_RECOVERY_CHILD_READY";
const RECOVERY_AFTER_ENV: &str = "HERDR_UI_RECOVERY_CHILD_AFTER";
const BEFORE_EXIT: &str = "HX_RECOVERY_BEFORE_EXIT";
const BETWEEN_CLIENTS: &str = "HX_RECOVERY_BETWEEN_CLIENTS";
const AFTER_REATTACH: &str = "HX_RECOVERY_AFTER_REATTACH";

#[test]
#[ignore = "requires a disposable live herdr fixture and separate product processes"]
fn live_terminal_process_recovery() {
    if let Ok(pane) = std::env::var(RECOVERY_PANE_ENV) {
        run_recovery_client(&pane);
        return;
    }
    let env = live_env().expect("set HERDR_UI_LIVE_SESSION to a running isolated fixture");
    let created = herdr_json(&env, &["workspace", "create", "--label", "cpui-process-recovery"]);
    let workspace = created["result"]["workspace"]["workspace_id"].as_str().expect("workspace");
    let pane = created["result"]["root_pane"]["pane_id"].as_str().expect("pane");
    assert_eq!(snapshot(&env)["focused_workspace_id"].as_str(), Some(workspace));
    let shell_pid = |env: &LiveEnv| {
        let info = herdr_json(env, &["pane", "process-info", "--pane", pane]);
        let process = info["result"].get("process_info").unwrap_or(&info["result"]);
        assert_eq!(process["pane_id"].as_str(), Some(pane));
        process["shell_pid"].as_u64().filter(|pid| *pid > 0).expect("fixture shell PID")
    };
    let send_marker = |text: &str| {
        let result = herdr_command(&env, &["pane", "run", pane, &format!("echo {text}")]);
        assert!(result.status.success(), "fixture marker command failed");
    };
    let contains_line = |text: &str| pane_read(&env, pane, 30).lines().any(|line| line.trim() == text);

    let original_pid = shell_pid(&env);
    send_marker(BEFORE_EXIT);
    let first_ready = env._base.join("first-client.json");
    let mut first = RecoveryClient::spawn(pane, &first_ready, false);
    let initial = first.wait_ready(&first_ready);
    first.0.kill().expect("terminate first product process");
    assert!(!first.0.wait().expect("reap first process").success());
    assert_eq!(shell_pid(&env), original_pid);
    assert!(contains_line(BEFORE_EXIT), "history survives first client exit");
    send_marker(BETWEEN_CLIENTS);

    let second_ready = env._base.join("second-client.json");
    let mut second = RecoveryClient::spawn(pane, &second_ready, true);
    let recovered = second.wait_ready(&second_ready);
    second.expect_success();
    assert_ne!(initial["client_pid"], recovered["client_pid"]);
    assert_eq!(shell_pid(&env), original_pid);
    for marker in [BEFORE_EXIT, BETWEEN_CLIENTS, AFTER_REATTACH] {
        assert!(contains_line(marker), "server history missing {marker}");
    }

    let dir = evidence_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let report = json!({
        "schema": "hoxay/cpui-offscreen-process-recovery-v1",
        "commit": git_sha(),
        "platform": std::env::consts::OS,
        "workspace": workspace,
        "pane": pane,
        "shell_pid": original_pid,
        "first_exit": "terminated",
        "initial_client": initial,
        "recovered_client": recovered,
        "server_markers": [BEFORE_EXIT, BETWEEN_CLIENTS, AFTER_REATTACH],
    });
    let path = dir.join("terminal-process-recovery.json");
    std::fs::write(&path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    eprintln!("process recovery: {}", path.display());
    assert!(herdr_command(&env, &["workspace", "close", workspace]).status.success());
}

struct RecoveryClient(Child);

impl RecoveryClient {
    fn spawn(pane: &str, ready: &Path, after_restart: bool) -> Self {
        Self(Command::new(std::env::current_exe().expect("offscreen test executable"))
            .args(["--exact", "live_terminal_process_recovery", "--ignored", "--nocapture"])
            .env(RECOVERY_PANE_ENV, pane)
            .env(RECOVERY_READY_ENV, ready)
            .env(RECOVERY_AFTER_ENV, if after_restart { "1" } else { "0" })
            .spawn()
            .expect("start isolated product worker"))
    }

    fn wait_ready(&mut self, path: &Path) -> Value {
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            if let Ok(bytes) = std::fs::read(path) {
                if let Ok(value) = serde_json::from_slice(&bytes) {
                    return value;
                }
            }
            assert!(self.0.try_wait().expect("poll product worker").is_none(), "product worker exited before readiness");
            assert!(Instant::now() < deadline, "product worker failed to become ready");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn expect_success(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.0.try_wait().expect("reap product worker") {
                assert!(status.success(), "recovered product worker exited {status}");
                return;
            }
            assert!(Instant::now() < deadline, "recovered product worker did not exit");
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

impl Drop for RecoveryClient {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn run_recovery_client(pane: &str) {
    let admission = herdr_bridge::live_guard::admit_live_session("HERDR_UI_LIVE_SESSION")
        .expect("isolated recovery fixture admission")
        .expect("isolated recovery fixture");
    admission.pin_env();
    let ready = PathBuf::from(std::env::var_os(RECOVERY_READY_ENV).expect("worker readiness path"));
    let after_restart = std::env::var(RECOVERY_AFTER_ENV).as_deref() == Ok("1");
    let mut rig = Rig::new();
    let key = TerminalHost::pane_key("local", pane);
    // Start at the default product route. The focused workspace arrives
    // in herdr's snapshot and the client must mount it without a route hint.
    assert!(rig.pump_until(15, "reattach and paint expected history", |rig| {
        rig.probe(&key).is_some_and(|probe| {
            probe.subscribed && probe.text_ops_painted > 0
                && probe.visible_text.contains(BEFORE_EXIT)
                && (!after_restart || probe.visible_text.contains(BETWEEN_CLIENTS))
        })
    }));
    if after_restart {
        let rect = rig.probe(&key).and_then(|probe| probe.rect).expect("reattached pane rect");
        let point = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        rig.frame(Some(&|input| {
            input.pointer = Some(point);
            input.pressed = true;
            input.down = true;
        }));
        rig.frame(Some(&|input| {
            input.pointer = Some(point);
            input.released = true;
            input.down = false;
        }));
        assert!(rig.pump_until(4, "focus recovered pane", |rig| rig.probe(&key).is_some_and(|p| p.focused)));
        rig.frame(Some(&|input| input.text.push_str(&format!("echo {AFTER_REATTACH}"))));
        rig.frame(Some(&|input| {
            input.keys.push(Key::Enter);
            input.shortcuts.push(Shortcut { key: KeyCode::Named(Key::Enter), mods: Mods::default() });
        }));
        assert!(rig.pump_until(5, "echo input after reattach", |rig| {
            rig.probe(&key).is_some_and(|p| p.visible_text.lines().any(|l| l.trim() == AFTER_REATTACH))
        }));
    }
    let probe = rig.probe(&key).unwrap();
    let report = json!({
        "client_pid": std::process::id(),
        "frames": rig.frames,
        "paint_ops": probe.text_ops_painted,
        "retained_history": probe.visible_text.contains(BEFORE_EXIT),
        "output_between_clients": probe.visible_text.contains(BETWEEN_CLIENTS),
        "input_after_reattach": probe.visible_text.lines().any(|line| line.trim() == AFTER_REATTACH),
    });
    std::fs::write(&ready, serde_json::to_vec(&report).unwrap()).unwrap();
    if !after_restart {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            rig.frame(None);
        }
        panic!("first product process was not terminated by its test parent");
    }
}

/* -------------------------------- test --------------------------------- */

#[test]
fn live_terminal_foundation_acceptance() {
    let Some(env) = live_env() else {
        eprintln!("terminal_live: HERDR_UI_LIVE_SESSION unset — skipped");
        return;
    };
    let t0 = Instant::now();
    let mut checks: Vec<Check> = Vec::new();

    // Seed BEFORE the client attaches (corpus rule): one workspace with
    // a single pane running the user's shell — a real PTY.
    let created = herdr_json(
        &env,
        &["workspace", "create", "--label", "l938-live", "--no-focus"],
    );
    let ws_id = created
        .pointer("/result/workspace/workspace_id")
        .and_then(Value::as_str)
        .expect("workspace.create returned no workspace_id")
        .to_string();
    let pane_id = created
        .pointer("/result/root_pane/pane_id")
        .and_then(Value::as_str)
        .expect("workspace.create returned no root_pane.pane_id")
        .to_string();
    eprintln!("terminal_live: session={} ws={ws_id} pane={pane_id}", env.session);

    let mut rig = Rig::new();
    // Route the shell at the seeded workspace — `derive_workspace`
    // prefers the route's workspace_id over the server-focused one, so
    // the mount lands on OUR pane even when the session has others.
    rig.app
        .router_mut()
        .navigate(&ui_cpui::router::Router::workspace_hash("local", &ws_id));
    // The host keys mounts "<machine>\u{1f}<pane_id>"; the machine is
    // the synthesized `local` registry entry.
    let pane_key = format!("local\u{1f}{pane_id}");

    // ---- attach lifecycle: bridge connect → snapshot → mount →
    // subscribe → first terminal_data -------------------------------
    let attached = rig.pump_until(60, "terminal mount + subscribe + data", |rig| {
        let keys = rig.mounted_keys();
        if !keys.contains(&pane_key) {
            return false;
        }
        rig.probe(&pane_key).is_some_and(|p| {
            p.subscribed && p.rect.is_some() && p.metrics.is_some()
        })
    });
    let probe0 = rig.probe(&pane_key);
    let (cols0, rows0) = probe0
        .as_ref()
        .and_then(|p| p.metrics)
        .map(|m| (m.cols, m.rows))
        .unwrap_or((0, 0));
    checks.push(if attached {
        Check::pass(
            "attach.lifecycle",
            json!({
                "frames": rig.frames,
                "cols": cols0,
                "rows": rows0,
                "subscribed": true,
                "outbox_types": probe0.as_ref().map(outbox_types),
            }),
        )
    } else {
        Check::fail(
            "attach.lifecycle",
            json!({
                "frames": rig.frames,
                "mounted": rig.mounted_keys(),
                "probe": probe0.as_ref().map(|p| json!({
                    "subscribed": p.subscribed,
                    "rect": p.rect.map(|r| json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h})),
                    "metrics": p.metrics.map(|m| json!({"cols": m.cols, "rows": m.rows})),
                    "dead": p.dead,
                })),
            }),
        )
    });

    // Give inbound terminal_data a moment to paint the cell grid —
    // bounded wait for real glyph content, not a fixed frame count:
    // a freshly attached pane may sit on a cleared screen until the
    // shell redraws its prompt.
    let saw_text = rig.pump_until(15, "visible terminal text", |rig| {
        rig.probe(&pane_key).is_some_and(|p| {
            p.visible_text.chars().any(|c| !c.is_whitespace())
        })
    });
    rig.pump(10);

    // ---- (i) cell-grid draw: non-background pixels inside the mount --
    let cell_grid = (|| {
        let probe = rig.probe(&pane_key)?;
        // Cumulative FillText ops handed to the painter — delta
        // `frame_ops` can legitimately read 0 between changes.
        let text_ops = probe.text_ops_painted;
        let paint_calls = rig.paint_calls();
        let visible_tail: String = probe
            .visible_text
            .lines()
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        let visible_head: String = probe
            .visible_text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .take(3)
            .collect::<Vec<_>>()
            .join("\n");
        let rect = probe.rect?;
        let snap = rig.off.snapshot();
        // Logical → physical pixels (snapshot is device px).
        let (x0, y0) = ((rect.x * SCALE) as u32, (rect.y * SCALE) as u32);
        let (x1, y1) = (
            ((rect.x + rect.w) * SCALE) as u32,
            ((rect.y + rect.h) * SCALE) as u32,
        );
        let (sw, sh) = (snap.width as usize, snap.height as usize);
        // Inset past the 1px hairline border; the terminal background is
        // opaque #000000 (surface_colors dark ramp).
        let inset = 8u32;
        let mut lit = 0u64;
        let mut total = 0u64;
        for y in (y0 + inset)..y1.saturating_sub(inset) {
            for x in (x0 + inset)..x1.saturating_sub(inset) {
                if x as usize >= sw || y as usize >= sh {
                    continue;
                }
                total += 1;
                let px = snap.pixels[y as usize * sw + x as usize];
                // 0xAARRGGBB — count anything not (near-)black.
                let (r, g, b) = ((px >> 16) & 0xff, (px >> 8) & 0xff, px & 0xff);
                if r + g + b > 24 {
                    lit += 1;
                }
            }
        }
        // Glyph coverage: a rendered prompt + echoed markers produce
        // thousands of lit px; cursor-only output stays in the low
        // hundreds. Require both ops and paint dispatch plus pixels.
        let ok = lit > 400 && total > 0 && text_ops > 0 && paint_calls > 0;
        let detail = json!({
            "lit_px": lit,
            "sampled_px": total,
            "snapshot": [snap.width, snap.height],
            "text_ops_painted": text_ops,
            "paint_calls": paint_calls,
            "surface_error": probe.surface_error,
            "first_data_hex": probe.first_data_hex,
            "saw_esu": probe.saw_esu,
            "data_frames": probe.data_frames,
            "visible_text_head": visible_head,
            "visible_text_tail": visible_tail,
            "saw_text_wait": saw_text,
        });
        Some((ok, detail))
    })();
    match cell_grid {
        Some((ok, detail)) => checks.push(if ok {
            Check::pass("cell_grid.paint", detail)
        } else {
            Check::fail("cell_grid.paint", detail)
        }),
        None => checks.push(Check::fail(
            "cell_grid.paint",
            json!({"reason": "no probe rect or empty snapshot"}),
        )),
    }

    // Snapshot PNG for the evidence bundle.
    {
        let snap = rig.off.snapshot();
        let dir = evidence_dir();
        std::fs::create_dir_all(&dir).ok();
        write_png(
            &dir.join("terminal-live.png"),
            &snap.pixels,
            snap.width,
            snap.height,
        );
    }

    // ---- focus: real click at the mount center ------------------------
    let center = rig.probe(&pane_key).and_then(|p| p.rect).map(|r| {
        (r.x + r.w / 2.0, r.y + r.h / 2.0)
    });
    if let Some((cx, cy)) = center {
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.pointer = Some((cx, cy));
            input.pressed = true;
            input.down = true;
        }));
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.pointer = Some((cx, cy));
            input.released = true;
            input.down = false;
        }));
        rig.pump(4);
    }
    let focused = rig
        .probe(&pane_key)
        .is_some_and(|p| p.focused);
    checks.push(if focused {
        Check::pass("focus.click", json!({"point": center}))
    } else {
        Check::fail("focus.click", json!({"point": center}))
    });

    // ---- (ii) keys: type a command + Enter, verify server-side -------
    let keys_marker = "HX938KEYS";
    rig.frame(Some(&|input: &mut cpui::Input| {
        input.text.push_str("echo HX938KEYS");
        let text_end = input.text.len();
        input.key_text_ranges.push(text_end..text_end);
        input.keys.push(Key::Enter);
        input.shortcuts.push(Shortcut {
            key: KeyCode::Named(Key::Enter),
            mods: Mods::default(),
        });
    }));
    // Let the bytes cross the bridge and the shell echo+run.
    std::thread::sleep(Duration::from_millis(700));
    rig.pump(4);
    let read_keys = pane_read(&env, &pane_id, 12);
    let keys_ok = read_keys
        .lines()
        .any(|l| l.trim() == keys_marker);
    let probe_keys = rig.probe(&pane_key);
    let wire_keys = probe_keys
        .as_ref()
        .map(|p| input_frames_contain(p, keys_marker))
        .unwrap_or(0);
    checks.push(if keys_ok && wire_keys > 0 {
        Check::pass(
            "input.keys",
            json!({
                "server_line": keys_marker,
                "wire_terminal_input_frames": wire_keys,
                "pane_tail": read_keys.lines().rev().take(4).collect::<Vec<_>>(),
            }),
        )
    } else {
        Check::fail(
            "input.keys",
            json!({
                "server_has_marker_line": keys_ok,
                "wire_terminal_input_frames": wire_keys,
                "pane_tail": read_keys.lines().rev().take(6).collect::<Vec<_>>(),
            }),
        )
    });

    // A focused shell control owns Enter even when the terminal host
    // retains the previously selected pane. Verify the wire, then return
    // focus to the pane for the remaining live-input checks.
    *rig.app.bridge().expect("live bridge").open_surface.borrow_mut() =
        Some(ui_cpui::right_panel::RightPanelSurface::Machines { id: "machines".into() });
    rig.pump(4);
    let add = rig.ctx.accessibility().nodes.into_iter().find_map(|(_, node)| {
        (node.role() == cpui::accesskit::Role::Button && node.label() == Some("Add surface"))
            .then(|| node.bounds()).flatten()
    }).expect("Add surface button");
    let point = ((add.x0 + add.x1) as f32 / 2.0, (add.y0 + add.y1) as f32 / 2.0);
    rig.frame(Some(&|i| { i.pointer = Some(point); i.pressed = true; i.down = true; }));
    rig.frame(Some(&|i| { i.pointer = Some(point); i.released = true; i.down = false; }));
    rig.frame(Some(&|i| i.keys.push(Key::Escape)));
    rig.pump(2);
    let before = rig.probe(&pane_key).expect("pane").outbox.len();
    rig.frame(Some(&|i| {
        i.keys.push(Key::Enter);
        i.shortcuts.push(Shortcut { key: KeyCode::Named(Key::Enter), mods: Mods::default() });
    }));
    rig.pump(2);
    let after = rig.probe(&pane_key).expect("pane").outbox;
    let leaked = after[before..].iter().filter(|f| f["type"] == "terminal_input").count();
    let opened = rig.ctx.accessibility().nodes.iter().any(|(_, node)| {
        node.role() == cpui::accesskit::Role::Menu && node.label() == Some("Add surface")
    });
    checks.push(if opened && leaked == 0 {
        Check::pass("input.focused_control", json!({"menu_opened": opened, "terminal_input_frames": leaked}))
    } else {
        Check::fail("input.focused_control", json!({"menu_opened": opened, "terminal_input_frames": leaked}))
    });
    rig.frame(Some(&|i| i.keys.push(Key::Escape)));
    rig.pump(2);
    let toggle = rig.ctx.accessibility().nodes.into_iter().find_map(|(_, node)| {
        (node.role() == cpui::accesskit::Role::Button && node.label() == Some("Toggle right panel"))
            .then(|| node.bounds()).flatten()
    }).expect("right panel toggle");
    let toggle = ((toggle.x0 + toggle.x1) as f32 / 2.0, (toggle.y0 + toggle.y1) as f32 / 2.0);
    rig.frame(Some(&|i| { i.pointer = Some(toggle); i.pressed = true; i.down = true; }));
    rig.frame(Some(&|i| { i.pointer = Some(toggle); i.released = true; i.down = false; }));
    rig.pump(3);
    let center = rig.probe(&pane_key).and_then(|p| p.rect).map(|r| (r.x + r.w / 2.0, r.y + r.h / 2.0));
    if let Some((cx, cy)) = center {
        rig.frame(Some(&|i| { i.pointer = Some((cx, cy)); i.pressed = true; i.down = true; }));
        rig.frame(Some(&|i| { i.pointer = Some((cx, cy)); i.released = true; i.down = false; }));
    }
    rig.pump(2);

    // ---- (iii) paste between text and Enter in one frame -------------
    let paste_marker = "HX938PASTE";
    let (cmd, ctrl) = if cfg!(target_os = "macos") {
        (true, false)
    } else {
        (false, true)
    };
    rig.frame(Some(&|input: &mut cpui::Input| {
        input.text.push_str("echo ");
        let paste_start = input.text.len();
        input.text.push_str(paste_marker);
        let paste_end = input.text.len();
        input.key_text_ranges.extend([paste_start..paste_end, paste_end..paste_end]);
        input.shortcuts.push(Shortcut {
            key: KeyCode::Char('v'),
            mods: Mods {
                cmd,
                ctrl,
                ..Mods::default()
            },
        });
        input.shortcuts.push(Shortcut {
            key: KeyCode::Named(Key::Enter),
            mods: Mods::default(),
        });
        input.keys.push(Key::Enter);
    }));
    let paste_ok = rig.pump_until(10, "ordered paste and Enter at the PTY", |_rig| {
        pane_read(&env, &pane_id, 12).lines().any(|line| line.trim() == paste_marker)
    });
    let ordered = rig.probe(&pane_key)
        .as_ref()
        .is_some_and(|probe| paste_arrived_between_keys(probe, paste_marker));
    let paste_detail = json!({
        "server_has_marker_line": paste_ok,
        "ordered_attach_input": ordered,
        "pane_tail": pane_read(&env, &pane_id, 12).lines().rev().take(6).collect::<Vec<_>>(),
    });
    checks.push(if paste_ok && ordered {
        Check::pass("input.paste", paste_detail)
    } else {
        Check::fail("input.paste", paste_detail)
    });

    // ---- (v) selection: primary-drag across cells --------------------
    // The two echo markers are on screen near the bottom; drag a wide
    // band over the last rows and read the committed selection text.
    let sel = (|| {
        let probe = rig.probe(&pane_key)?;
        let rect = probe.rect?;
        let m = probe.metrics?;
        // Aim at a row that actually holds glyphs — the echo markers
        // sit wherever the cursor left them, not necessarily near the
        // bottom (`rows - 4` was landing on blank rows).
        let row = probe
            .visible_rows
            .iter()
            .rev()
            .find(|(_, t)| t.contains("HX938"))
            .or_else(|| {
                probe
                    .visible_rows
                    .iter()
                    .rev()
                    .find(|(_, t)| !t.trim().is_empty())
            })
            .map(|(y, _)| *y)?;
        let y = f64::from(rect.y) + f64::from(row) * m.cell_h + m.cell_h * 0.5;
        // Start inside column 0 — `rect.x + cell_w` lands on column 1
        // and clips the first glyph off the selection.
        let x1 = f64::from(rect.x) + m.cell_w * 0.5;
        let x2 = f64::from(rect.x) + m.cell_w * (f64::from(m.cols.min(70)) - 1.0);
        Some((x1 as f32, x2 as f32, y as f32))
    })();
    if let Some((x1, x2, y)) = sel {
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.pointer = Some((x1, y));
            input.pressed = true;
            input.down = true;
        }));
        // Drag across in a few steps so pointer_move events land.
        for i in 1..=4 {
            let t = i as f32 / 4.0;
            let x = x1 + (x2 - x1) * t;
            rig.frame(Some(&move |input: &mut cpui::Input| {
                input.pointer = Some((x, y));
                input.down = true;
            }));
        }
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.pointer = Some((x2, y));
            input.released = true;
            input.down = false;
        }));
        rig.pump(4);
    }
    let probe_sel = rig.probe(&pane_key);
    let (sel_range, sel_text) = probe_sel
        .as_ref()
        .map(|p| (p.selection, p.selection_text.clone()))
        .unwrap_or((None, None));
    let sel_text = sel_text.unwrap_or_default();
    let sel_ok = sel_range.is_some()
        && !sel_text.trim().is_empty()
        && sel_text.contains("HX938");
    // Structured mouse reports should also have hit the outbox during
    // the drag (has_on_mouse attach contract) — the shell has no mouse
    // mode so the server drops them, but the frames prove the path.
    let mouse_frames = probe_sel
        .as_ref()
        .map(|p| {
            p.outbox
                .iter()
                .filter(|f| f.get("type").and_then(Value::as_str) == Some("terminal_mouse"))
                .count()
        })
        .unwrap_or(0);
    checks.push(if sel_ok {
        Check::pass(
            "selection.drag",
            json!({
                "range": sel_range.map(|r| json!({
                    "start": {"x": r.start.x, "y": r.start.y},
                    "end": {"x": r.end.x, "y": r.end.y},
                })),
                "text_sample": sel_text.chars().take(120).collect::<String>(),
                "terminal_mouse_frames": mouse_frames,
            }),
        )
    } else {
        Check::fail(
            "selection.drag",
            json!({
                "range": sel_range.map(|r| json!({
                    "start": {"x": r.start.x, "y": r.start.y},
                    "end": {"x": r.end.x, "y": r.end.y},
                })),
                "text_sample": sel_text.chars().take(120).collect::<String>(),
                "terminal_mouse_frames": mouse_frames,
            }),
        )
    });
    // ---- (viii) pane links: hover → resolve → regions → click →
    // activate → platform open (issue #751, #938 live leg). A URL is
    // echoed into the pane; hovering a cell inside it fires the
    // debounced `pane.link.resolve`, the result installs link regions,
    // and a press+release on the same cell sends `pane.link.activate`.
    // The platform open is rerouted through HOXAY_CPUI_URL_OPENER so
    // the full chain is observed without launching a real browser.
    let dir0 = evidence_dir();
    std::fs::create_dir_all(&dir0).ok();
    let opened = dir0.join("link-opened.txt");
    // Platform opener recorder: Unix gets an executable shell script;
    // Windows routes `cmd.exe /c link-opener.bat <url>` through the
    // HOXAY_CPUI_URL_OPENER_ARGS hook (batch files are not directly
    // spawnable).
    #[cfg(unix)]
    {
        let opener = dir0.join("link-opener.sh");
        std::fs::write(
            &opener,
            format!("#!/bin/sh\necho \"$1\" >> '{}'\n", opened.display()),
        )
        .ok();
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&opener, std::fs::Permissions::from_mode(0o755));
        }
        std::env::set_var("HOXAY_CPUI_URL_OPENER", &opener);
    }
    #[cfg(windows)]
    {
        let opener = dir0.join("link-opener.bat");
        std::fs::write(
            &opener,
            format!("@echo off\r\necho %~1>> \"{}\"\r\n", opened.display()),
        )
        .ok();
        std::env::set_var("HOXAY_CPUI_URL_OPENER", r"C:\Windows\System32\cmd.exe");
        std::env::set_var(
            "HOXAY_CPUI_URL_OPENER_ARGS",
            format!("/c {}", opener.display()),
        );
    }

    let _ = Command::new("herdr")
        .arg("--session")
        .arg(&env.session)
        .args(["pane", "run", &pane_id, "echo https://example.com/hx938-link"])
        .output();
    let link_row = rig.pump_until(20, "link row visible", |rig| {
        rig.probe(&pane_key).is_some_and(|p| {
            p.visible_rows
                .iter()
                .any(|(_, t)| t.contains("example.com"))
        })
    });
    // Cell inside the URL: middle of "example.com" on its row.
    let link_cell = rig.probe(&pane_key).and_then(|p| {
        let (row_y, text) = p
            .visible_rows
            .iter()
            .find(|(_, t)| t.contains("example.com"))
            .map(|(y, t)| (*y, t.clone()))?;
        let col = text.find("example.com")? + 5;
        let rect = p.rect?;
        let m = p.metrics?;
        Some((
            (f64::from(rect.x) + (col as f64 + 0.5) * m.cell_w) as f32,
            (f64::from(rect.y) + (f64::from(row_y) + 0.5) * m.cell_h) as f32,
        ))
    });
    let mut link_resolve = false;
    let mut link_regions = false;
    // `link_cell` is Some only when the URL row is in visible_rows.
    if let Some((x, y)) = link_cell {
        // Hover only — Input keeps `pointer` across frames, so one
        // injection holds the probe cell stable through the debounce.
        rig.frame(Some(&move |input: &mut cpui::Input| {
            input.pointer = Some((x, y));
        }));
        link_resolve = rig.pump_until(15, "pane.link.resolve", |rig| {
            rig.probe(&pane_key).is_some_and(|p| {
                p.outbox.iter().any(|f| {
                    f.get("type").and_then(Value::as_str) == Some("rpc")
                        && f.get("method").and_then(Value::as_str)
                            == Some("pane.link.resolve")
                })
            })
        });
        link_regions = rig.pump_until(15, "link regions installed", |rig| {
            rig.probe(&pane_key)
                .is_some_and(|p| p.link_regions_active)
        });
        // Press + release on the same cell → LinkActivate.
        rig.frame(Some(&move |input: &mut cpui::Input| {
            input.pointer = Some((x, y));
            input.pressed = true;
            input.down = true;
        }));
        rig.frame(Some(&move |input: &mut cpui::Input| {
            input.pointer = Some((x, y));
            input.released = true;
            input.down = false;
        }));
        rig.pump(6);
    }
    let link_probe = rig.probe(&pane_key);
    let activate_sent = link_probe.as_ref().is_some_and(|p| {
        p.outbox.iter().any(|f| {
            f.get("type").and_then(Value::as_str) == Some("rpc")
                && f.get("method").and_then(Value::as_str) == Some("pane.link.activate")
        })
    });
    // The lnk-act- rpc_result drains into link_open_urls → open_url →
    // the HOXAY_CPUI_URL_OPENER script appends the URL.
    let opened_ok = rig.pump_until(15, "link opener fired", |_rig| {
        std::fs::read_to_string(&opened)
            .is_ok_and(|s| s.contains("https://example.com/hx938-link"))
    });
    checks.push(if link_row
        && link_resolve
        && link_regions
        && activate_sent
        && opened_ok
    {
        Check::pass(
            "link.hover-activate",
            json!({
                "resolve_sent": link_resolve,
                "regions_installed": link_regions,
                "activate_sent": activate_sent,
                "opener_fired": opened_ok,
                "cell": link_cell.map(|(x, y)| json!({"x": x, "y": y})),
            }),
        )
    } else {
        Check::fail(
            "link.hover-activate",
            json!({
                "row_visible": link_row,
                "resolve_sent": link_resolve,
                "regions_installed": link_regions,
                "activate_sent": activate_sent,
                "opener_fired": opened_ok,
                "cell": link_cell.map(|(x, y)| json!({"x": x, "y": y})),
            }),
        )
    });
    rig.pump(4);

    // ---- (vii) IME: preedit injection → marked-text overlay + caret
    // (issue #1034). `Context::inject_input` carries `Input.preedit`
    // like a platform IME frame; the focused mount's surface must run
    // composition_start (ImeAnchor + ImeView requests), the host must
    // latch them, `paint` must draw the marked text, and clearing the
    // preedit must end the composition with no bytes sent (cancel).
    let ime_check = (|| {
        let before = rig.probe(&pane_key)?;
        if !before.focused {
            return Some((false, json!({"reason": "mount not focused"})));
        }
        let draws_before = before.ime_draws_painted;
        // Composition start: preedit appears, persists across frames
        // (Input::end_frame keeps it, like a real IME session).
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.preedit = "あ".into();
        }));
        let composing = rig.pump_until(10, "ime overlay latch", |rig| {
            rig.probe(&pane_key).is_some_and(|p| {
                p.ime_text.as_deref() == Some("あ")
                    && p.ime_anchor.is_some()
                    && p.ime_draws_painted > draws_before
            })
        });
        let mid = rig.probe(&pane_key);
        // Steady-state marked-text update: change the preedit, expect
        // the mirror (no new anchor needed).
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.preedit = "あい".into();
        }));
        rig.pump(4);
        let updated = rig.probe(&pane_key);
        // Cancel: preedit clears with no commit text — nothing may be
        // sent to the pty.
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.preedit.clear();
        }));
        rig.pump(4);
        let after = rig.probe(&pane_key);
        let cleared = after
            .as_ref()
            .is_some_and(|p| p.ime_text.is_none());
        let anchor = mid.as_ref().and_then(|p| p.ime_anchor);
        let ok = composing
            && cleared
            && updated
                .as_ref()
                .is_some_and(|p| p.ime_text.as_deref() == Some("あい"));
        Some((
            ok,
            json!({
                "preedit_latched": mid.as_ref().map(|p| p.ime_text.clone()),
                "preedit_updated": updated.as_ref().map(|p| p.ime_text.clone()),
                "ime_anchor": anchor.map(|r| json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h})),
                "ime_draws_delta": after.as_ref().map(|p| p.ime_draws_painted).unwrap_or(0) as i64 - draws_before as i64,
                "cleared_after_cancel": cleared,
            }),
        ))
    })();
    match ime_check {
        Some((ok, detail)) => checks.push(if ok {
            Check::pass("ime.preedit", detail)
        } else {
            Check::fail("ime.preedit", detail)
        }),
        None => checks.push(Check::fail(
            "ime.preedit",
            json!({"reason": "no probe for mount"}),
        )),
    }

    // Pure-red pixel count inside the mount rect — the kitty test
    // image is a solid 32x24 RGBA red block; the dark terminal
    // background never produces r>200 && g<60 && b<60.
    let red_px_in_mount = |rig: &mut Rig| -> Option<u64> {
        let probe = rig.app.terminals_mut().probe(&pane_key)?;
        let rect = probe.rect?;
        let snap = rig.off.snapshot();
        let (x0, y0) = ((rect.x * SCALE) as u32, (rect.y * SCALE) as u32);
        let (x1, y1) = (
            ((rect.x + rect.w) * SCALE) as u32,
            ((rect.y + rect.h) * SCALE) as u32,
        );
        let sw = snap.width as usize;
        let mut red = 0u64;
        for y in y0..y1.min(snap.height) {
            for x in x0..x1.min(snap.width) {
                let px = snap.pixels[y as usize * sw + x as usize];
                let (r, g, b) = ((px >> 16) & 0xff, (px >> 8) & 0xff, px & 0xff);
                if r > 200 && g < 60 && b < 60 {
                    red += 1;
                }
            }
        }
        Some(red)
    };

    // ---- (ix) kitty DrawImage: APC image → painted pixels (#1419) --
    // The shell emits a kitty graphics transmission (`f=24` raw RGB,
    // 32x24 solid red, single chunk — `m=1` would promise more chunks
    // and the image would never complete; the payload is base64 per
    // the protocol). The scene stores it under `ImageRef::Kitty` and
    // the painter blits `DrawImage`. Before the #1419 wiring the
    // surface had no `ImageSource`, so every image op was counted in
    // `images_skipped` and never reached the frame.
    //
    // KNOWN UPSTREAM GAP (herdrdev/herdr#6453): TerminalAttach clients
    // never receive Kitty graphics — `FrameData.graphics` is never
    // populated for the TerminalAnsi render path and
    // `ServerMessage::Graphics` is never sent to non-shell clients.
    // This check therefore asserts the gap signature: the APC never
    // appears in the server→client stream and nothing paints. If
    // either changes the upstream gap closed — fail so the check can
    // be rewritten against the real contract.
    let kitty = {
        let before = red_px_in_mount(&mut rig).unwrap_or(0);
        // Kitty APC data is base64 *text* — the engine decodes it — so
        // the on-the-wire sequence is pure ASCII: header + base64(RGB)
        // + ST. That whole ASCII blob is itself base64-encoded for the
        // shell trip and reassembled through a temp file in <1 KB
        // lines (a single typed line that size overruns the pty input
        // queue). `f=24` = raw RGB (3 bytes/px), `t=d` direct medium,
        // `a=T` transmit-and-display; 32x24 solid red.
        let mut apc = b"\x1b_Ga=T,t=d,f=24,s=32,v=24,q=2;".to_vec();
        let px = [255u8, 0, 0];
        let mut rgb = Vec::with_capacity(3 * 32 * 24);
        for _ in 0..32 * 24 {
            rgb.extend_from_slice(&px);
        }
        apc.extend_from_slice(herdr_bridge::base64_encode(&rgb).as_bytes());
        apc.extend_from_slice(b"\x1b\\");
        let b64 = herdr_bridge::base64_encode(&apc);
        let path = "/tmp/hx938-kitty.b64";
        // 128-char chunks: 700-char lines left zsh in PS2 continuation
        // (an unterminated quote swallowed the decode commands).
        for (i, chunk) in b64.as_bytes().chunks(128).enumerate() {
            let op = if i == 0 { ">" } else { ">>" };
            let command = format!("printf '%s' '{}' {op} {path}", String::from_utf8_lossy(chunk));
            rig.frame(Some(&|input: &mut cpui::Input| {
                input.text.push_str(&command);
            }));
            rig.frame(Some(&|input: &mut cpui::Input| {
                input.keys.push(Key::Enter);
                input.shortcuts.push(Shortcut {
                    key: KeyCode::Named(Key::Enter),
                    mods: Mods::default(),
                });
            }));
            rig.pump(4);
        }
        // Verify assembly landed intact before decoding — `wc -c`
        // output stays on screen (the APC itself is invisible).
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.text.push_str(&format!("wc -c < {path}"));
        }));
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.keys.push(Key::Enter);
            input.shortcuts.push(Shortcut {
                key: KeyCode::Named(Key::Enter),
                mods: Mods::default(),
            });
        }));
        rig.pump(6);
        let assembled: Option<usize> = pane_read(&env, &pane_id, 12)
            .lines()
            .rev()
            .take(8)
            .filter_map(|l| l.trim().parse::<usize>().ok())
            .next();
        // Decode to stdout — the APC bytes go straight to the pty.
        // macOS `base64` reads stdin only; a file argument prints usage.
        for command in [
            format!("cat {path} | base64 -d"),
            format!("rm -f {path}"),
        ] {
            rig.frame(Some(&|input: &mut cpui::Input| {
                input.text.push_str(&command);
            }));
            rig.frame(Some(&|input: &mut cpui::Input| {
                input.keys.push(Key::Enter);
                input.shortcuts.push(Shortcut {
                    key: KeyCode::Named(Key::Enter),
                    mods: Mods::default(),
                });
            }));
            rig.pump(4);
        }
        // Wait for the APC to cross the bridge and a repaint to land.
        let painted = rig.pump_until(10, "kitty image pixels", |rig| {
            red_px_in_mount(rig).is_some_and(|n| n > 500)
        });
        let after = red_px_in_mount(&mut rig).unwrap_or(0);
        // Gap signature: the APC introducer never reached the client
        // and nothing painted. If herdr starts forwarding Kitty
        // graphics to attach clients this fails — rewrite the check
        // against the delivered contract then.
        let apc_in_stream = rig
            .probe(&pane_key)
            .map(|p| {
                p.data_log
                    .windows(3)
                    .any(|w| w == b"\x1b_G")
            })
            .unwrap_or(false);
        let tail: Vec<String> = pane_read(&env, &pane_id, 10)
            .lines()
            .rev()
            .take(6)
            .map(str::to_string)
            .collect();
        Some((
            !apc_in_stream && !painted && after <= 500,
            json!({
                "red_px_before": before,
                "red_px_after": after,
                "painted_wait": painted,
                "apc_in_stream": apc_in_stream,
                "assembled_b64_bytes": assembled,
                "expected_b64_bytes": b64.len(),
                "pane_tail": tail,
                "upstream_gap": "herdrdev/herdr#6453 — TerminalAttach clients never receive Kitty graphics",
            }),
        ))
    };
    match kitty {
        Some((ok, detail)) => checks.push(if ok {
            Check::pass("kitty.draw_image.upstream_gap", detail)
        } else {
            Check::fail("kitty.draw_image.upstream_gap", detail)
        }),
        None => checks.push(Check::fail(
            "kitty.draw_image.upstream_gap",
            json!({"reason": "no probe rect for mount"}),
        )),
    }

    // ---- (iv) scroll: wheel up over scrollback, verify server-side ---
    // Seed scrollback through the server (setup, like seedFixture —
    // the scroll gesture itself goes through the client).
    let scrollback_command = if cfg!(windows) { "1..100" } else { "seq 1 100" };
    let seeded = Command::new("herdr")
        .arg("--session")
        .arg(&env.session)
        .args(["pane", "run", &pane_id, scrollback_command])
        .output()
        .expect("fixture scrollback command did not start");
    assert!(seeded.status.success(), "fixture scrollback command failed");
    // Wait for the seq output to actually reach the pane — `offset == 0`
    // is trivially true before scrollback exists, so poll the pane text
    // for the last line instead.
    rig.pump_until(20, "scrollback delivery", |_rig| {
        pane_read(&env, &pane_id, 200)
            .lines()
            .any(|l| l.trim() == "100")
    });
    rig.pump(20);

    let scroll_point = rig.probe(&pane_key).and_then(|p| p.rect).map(|r| {
        (r.x + r.w / 2.0, r.y + r.h / 2.0)
    });
    let mut scroll_up_ok = false;
    let mut scroll_down_ok = false;
    let mut scroll_detail = json!({});
    if let Some((sx, sy)) = scroll_point {
        // -240px ≈ 6 lines up (WHEEL_PIXELS_PER_LINE = 40).
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.pointer = Some((sx, sy));
            input.scroll = -240.0;
        }));
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.pointer = Some((sx, sy));
            input.scroll = -240.0;
        }));
        rig.pump(6);
        scroll_up_ok = rig.pump_until(15, "server scroll offset > 0", |_rig| {
            pane_scroll_offset(&env, &pane_id).is_some_and(|o| o > 0)
        });
        let offset_up = pane_scroll_offset(&env, &pane_id);
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.pointer = Some((sx, sy));
            input.scroll = 240.0;
        }));
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.pointer = Some((sx, sy));
            input.scroll = 240.0;
        }));
        rig.pump(6);
        scroll_down_ok = rig.pump_until(15, "server scroll offset back to 0", |_rig| {
            pane_scroll_offset(&env, &pane_id) == Some(0)
        });
        let probe_scroll = rig.probe(&pane_key);
        let scroll_frames = probe_scroll
            .as_ref()
            .map(|p| {
                p.outbox
                    .iter()
                    .filter(|f| f.get("type").and_then(Value::as_str) == Some("terminal_scroll"))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        scroll_detail = json!({
            "offset_after_up": offset_up,
            "offset_after_down": pane_scroll_offset(&env, &pane_id),
            "terminal_scroll_frames": scroll_frames,
        });
    } else {
        scroll_detail = json!({"reason": "no mount rect for wheel target"});
    }
    checks.push(if scroll_up_ok && scroll_down_ok {
        Check::pass("scroll.wheel", scroll_detail)
    } else {
        Check::fail("scroll.wheel", scroll_detail)
    });

    // ---- (vi) resize: shrink the offscreen target, verify pty size ---
    let (cols_before, rows_before) = rig
        .probe(&pane_key)
        .and_then(|p| p.metrics)
        .map(|m| (m.cols, m.rows))
        .unwrap_or((cols0, rows0));
    rig.off = Offscreen::with_fonts(720.0, 480.0, SCALE, &rig.fonts).expect("offscreen resize");
    rig.pump_until(20, "remeasure after resize", |rig| {
        rig.probe(&pane_key)
            .and_then(|p| p.metrics)
            .is_some_and(|m| (m.cols, m.rows) != (cols_before, rows_before))
    });
    rig.pump(10);
    let probe_resize = rig.probe(&pane_key);
    let (cols_after, rows_after) = probe_resize
        .as_ref()
        .and_then(|p| p.metrics)
        .map(|m| (m.cols, m.rows))
        .unwrap_or((0, 0));
    let resize_frames: Vec<Value> = probe_resize
        .as_ref()
        .map(|p| {
            p.outbox
                .iter()
                .filter(|f| f.get("type").and_then(Value::as_str) == Some("terminal_resize"))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let resize_wire_ok = resize_frames.iter().any(|f| {
        f.get("cols").and_then(Value::as_u64) == Some(cols_after as u64)
            && f.get("rows").and_then(Value::as_u64) == Some(rows_after as u64)
    });
    // Server-side truth: the pane's own console reports the winsize
    // herdr applied from `terminal_resize`. Unix shells answer `stty
    // size` ("rows cols"); Windows PowerShell has no stty, so the conpty
    // session answers `[Console]::WindowWidth`/`WindowHeight` ("cols"
    // then "rows" on separate lines).
    let size_probe = if cfg!(windows) {
        "[Console]::WindowWidth;[Console]::WindowHeight"
    } else {
        "stty size"
    };
    rig.frame(Some(&|input: &mut cpui::Input| {
        input.text.push_str(size_probe);
    }));
    rig.frame(Some(&|input: &mut cpui::Input| {
        input.keys.push(Key::Enter);
        input.shortcuts.push(Shortcut {
            key: KeyCode::Named(Key::Enter),
            mods: Mods::default(),
        });
    }));
    std::thread::sleep(Duration::from_millis(700));
    rig.pump(4);
    let read_size = pane_read(&env, &pane_id, 8);
    // Last numeric lines of the pane tail: stty prints one "rows cols"
    // line; the .NET probe prints "cols" then "rows" on two lines.
    let numeric_tail: Vec<String> = read_size
        .lines()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .take(4)
        .filter(|l| l.trim().chars().all(|c| c.is_ascii_digit() || c == ' '))
        .map(|l| l.trim().to_string())
        .collect();
    let server_size_ok = if cfg!(windows) {
        // numeric_tail is bottom-up: [rows, cols, ...]
        numeric_tail.len() >= 2
            && numeric_tail[0].parse::<i64>().ok() == Some(rows_after as i64)
            && numeric_tail[1].parse::<i64>().ok() == Some(cols_after as i64)
    } else {
        numeric_tail
            .first()
            .and_then(|l| {
                let mut it = l.split_whitespace();
                match (it.next(), it.next()) {
                    (Some(r), Some(c)) => Some((r.parse::<i64>().ok()?, c.parse::<i64>().ok()?)),
                    _ => None,
                }
            })
            .is_some_and(|(r, c)| r == rows_after as i64 && c == cols_after as i64)
    };
    let size_line = numeric_tail.first().cloned().unwrap_or_default();
    let size_tail: Vec<&str> = read_size.lines().rev().take(6).collect();
    checks.push(if (cols_after, rows_after) != (cols_before, rows_before)
        && resize_wire_ok
        && server_size_ok
    {
        Check::pass(
            "resize.window",
            json!({
                "grid_before": [cols_before, rows_before],
                "grid_after": [cols_after, rows_after],
                "terminal_resize_frames": resize_frames,
                "server_size": size_line,
            }),
        )
    } else {
        Check::fail(
            "resize.window",
            json!({
                "grid_before": [cols_before, rows_before],
                "grid_after": [cols_after, rows_after],
                "terminal_resize_frames": resize_frames,
                "server_size": size_line,
                "size_tail": size_tail,
            }),
        )
    });

    // ---- (x) DECSET 1004 focus reporting — upstream gap probe ------
    // Runs after resize so the `cat` below cannot swallow later
    // scroll-seeding input. `printf` enables mode 1004 in the pane
    // emulator, then `cat` echoes whatever the surface reports back.
    //
    // KNOWN UPSTREAM GAP (herdrdev/herdr#6452, hoxay#1016): herdr
    // consumes `?1004h` into the pane's InputState and `render_ansi`
    // only re-emits visual cells, so the mode never reaches this
    // surface; focus events are also routed only to ClientShell
    // clients, not TerminalAttach. The client-side report path
    // (#1418, `TerminalSurface::report_focus`) is covered by rig
    // tests but cannot engage through the bridge today.
    //
    // This check therefore asserts the gap signature — mode stays
    // invisible and no CSI I/O is emitted — so the suite stays green
    // while recording the boundary. When upstream lands a fix the
    // signature breaks and this check fails loudly, prompting the
    // real-report assertion to be restored.
    let focus_reports = {
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.text.push_str("printf '\\033[?1004h'; cat");
        }));
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.keys.push(Key::Enter);
            input.shortcuts.push(Shortcut {
                key: KeyCode::Named(Key::Enter),
                mods: Mods::default(),
            });
        }));
        std::thread::sleep(Duration::from_millis(500));
        rig.pump(6);
        // Mode probe before the find chord: distinguishes "DECSET never
        // reached the surface" from "report path broken".
        let probe_cat = rig.probe(&pane_key);
        let mode_after_cat = probe_cat
            .as_ref()
            .map(|p| p.focus_reports)
            .unwrap_or(false);
        let decset_in_log = probe_cat
            .as_ref()
            .map(|p| {
                p.data_log
                    .windows(8)
                    .any(|w| w == b"\x1b[?1004h")
            })
            .unwrap_or(false);
        // `pane.find` chord — ⌘F on macOS, Ctrl+Shift+F elsewhere.
        let (cmd, ctrl, shift) = if cfg!(target_os = "macos") {
            (true, false, false)
        } else {
            (false, true, true)
        };
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.shortcuts.push(Shortcut {
                key: KeyCode::Char('f'),
                mods: Mods {
                    cmd,
                    ctrl,
                    shift,
                    ..Mods::default()
                },
            });
        }));
        let find_wait = rig.pump_until(10, "find bar open", |rig| {
            rig.app.terminals_mut().find_open(&pane_key)
        });
        let find_open_after_chord = rig.app.terminals_mut().find_open(&pane_key);
        let probe_open = rig.probe(&pane_key);
        let focus_reports_open = probe_open.as_ref().map(|p| p.focus_reports);
        let out_after_open = probe_open
            .as_ref()
            .map(|p| input_frames_contain(p, "\u{1b}[O"))
            .unwrap_or(0);
        // Let the bar's autofocus land before Escape — the close is
        // gated on the input holding focus (`resp.focused()`).
        rig.pump(4);
        // Close the find bar — Escape is handled by its focused input.
        rig.frame(Some(&|input: &mut cpui::Input| {
            input.keys.push(Key::Escape);
            input.shortcuts.push(Shortcut {
                key: KeyCode::Named(Key::Escape),
                mods: Mods::default(),
            });
        }));
        rig.pump(8);
        let probe_closed = rig.probe(&pane_key);
        let out_total = probe_closed
            .as_ref()
            .map(|p| input_frames_contain(p, "\u{1b}[O"))
            .unwrap_or(0);
        let inn = probe_closed
            .as_ref()
            .map(|p| input_frames_contain(p, "\u{1b}[I"))
            .unwrap_or(0);
        // Diagnostics: how many terminal_input frames exist at all and
        // how many carry any ESC byte — distinguishes "reports never
        // emitted" from "needle mismatch".
        let (ti_total, ti_esc, esc_payloads, ti_payloads, tail) = probe_closed
            .as_ref()
            .map(|p| {
                let mut total = 0usize;
                let mut esc = 0usize;
                let mut payloads = Vec::new();
                let mut all_payloads = Vec::new();
                for f in &p.outbox {
                    if f.get("type").and_then(Value::as_str) != Some("terminal_input") {
                        continue;
                    }
                    total += 1;
                    if let Some(bytes) = f
                        .get("data")
                        .and_then(Value::as_str)
                        .and_then(herdr_bridge::base64_decode)
                    {
                        all_payloads.push(
                            bytes[..bytes.len().min(16)]
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect::<String>(),
                        );
                        if bytes.contains(&0x1b) {
                            esc += 1;
                            payloads.push(
                                bytes[..bytes.len().min(24)]
                                    .iter()
                                    .map(|b| format!("{b:02x}"))
                                    .collect::<String>(),
                            );
                        }
                    }
                }
                let tail: Vec<String> = pane_read(&env, &pane_id, 15)
                    .lines()
                    .rev()
                    .take(8)
                    .map(str::to_string)
                    .collect();
                (total, esc, payloads, all_payloads, tail)
            })
            .unwrap_or((0, 0, Vec::new(), Vec::new(), Vec::new()));
        // Gap signature: the DECSET never became visible to the surface
        // and no focus reports were emitted. If either changes, the
        // upstream gap closed (or a regression appeared) — fail so the
        // check can be rewritten against the real contract.
        let gap_holds = !mode_after_cat
            && focus_reports_open != Some(true)
            && !probe_closed
                .as_ref()
                .map(|p| p.focus_reports)
                .unwrap_or(false)
            && out_total == 0
            && inn == 0;
        Some((
            gap_holds,
            json!({
                "csi_o_frames": out_total,
                "csi_i_frames": inn,
                "csi_o_at_find_open": out_after_open,
                "terminal_input_frames": ti_total,
                "terminal_input_esc_frames": ti_esc,
                "esc_payloads": esc_payloads,
                "ti_payloads_head": ti_payloads.iter().take(24).collect::<Vec<_>>(),
                "pane_tail": tail,
                "find_wait": find_wait,
                "find_open_after_chord": find_open_after_chord,
                "focus_reports_mode_open": focus_reports_open,
                "focus_reports_mode_after_cat": mode_after_cat,
                "decset_1004_in_data_log": decset_in_log,
                "focus_reports_mode_closed": probe_closed.as_ref().map(|p| p.focus_reports),
                "find_open_after_escape": rig
                    .app
                    .terminals_mut()
                    .find_open(&pane_key),
                "upstream_gap": "herdrdev/herdr#6452 — TerminalAttach clients get no mode state or focus events",
            }),
        ))
    };
    match focus_reports {
        Some((ok, detail)) => checks.push(if ok {
            Check::pass("focus_reporting.upstream_gap", detail)
        } else {
            Check::fail("focus_reporting.upstream_gap", detail)
        }),
        None => checks.push(Check::fail(
            "focus_reporting.upstream_gap",
            json!({"reason": "no probe for mount"}),
        )),
    }

    // ---- forensics counters: inbound data flowed --------------------
    let dump = rig.app.forensics().lock().unwrap().dump_json("terminal_live");
    let term_data = dump
        .pointer("/bridgeFrameCounts/terminal_data")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let delivery = dump
        .pointer("/perf/deliveryBytesTotal")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    // Late surface truth — the cell-grid pixel check reads early; the
    // scene's row cache and painter ledger are re-read here so a
    // mid-run invalidate/collect failure is visible in evidence.
    let late_probe = rig.probe(&pane_key);
    let late_detail = late_probe.as_ref().map(|p| {
        json!({
            "text_ops_painted": p.text_ops_painted,
            "frame_ops": {"text": p.frame_ops.0, "overlay": p.frame_ops.1},
            "surface_error": p.surface_error,
            "metrics": p.metrics.map(|m| json!({"cols": m.cols, "rows": m.rows, "cell_w": m.cell_w, "cell_h": m.cell_h})),
            "visible_text_tail": p.visible_text.lines().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"),
        })
    });
    checks.push(if term_data > 0 && delivery > 0 {
        Check::pass(
            "attach.inbound",
            json!({
                "terminal_data_frames": term_data,
                "delivery_bytes": delivery,
                "attach_count": dump.pointer("/perf/attachCount"),
                "surface": late_detail,
            }),
        )
    } else {
        Check::fail(
            "attach.inbound",
            json!({
                "terminal_data_frames": term_data,
                "delivery_bytes": delivery,
                "surface": late_detail,
            }),
        )
    });

    /* ------------------------- evidence write ------------------------ */
    let failed = checks.iter().filter(|c| !c.ok).count();
    let record = json!({
        "format": "herdr-t3/terminal-live-evidence",
        "version": 1,
        "issue": 938,
        "gate": "L1d",
        "session": env.session,
        "workspace_id": ws_id,
        "pane_id": pane_id,
        "git_sha": git_sha(),
        "elapsed_ms": t0.elapsed().as_millis() as u64,
        "frames_driven": rig.frames,
        "window": {"logical": [WIN_W, WIN_H], "scale": SCALE, "resized_to": [720.0, 480.0]},
        "checks": checks.iter().map(|c| json!({
            "name": c.name,
            "status": if c.ok { "pass" } else { "fail" },
            "detail": c.detail,
        })).collect::<Vec<_>>(),
        "verdict": if failed == 0 { "PASS" } else { "FAIL" },
        "captures": {"snapshot": "terminal-live.png"},
    });
    // Raw attach stream for offline replay/diagnosis.
    if let Some(p) = rig.probe(&pane_key) {
        if !p.data_log.is_empty() {
            let dir = evidence_dir();
            std::fs::create_dir_all(&dir).ok();
            std::fs::write(dir.join("attach-stream.bin"), &p.data_log).ok();
        }
    }

    let dir = evidence_dir();
    std::fs::create_dir_all(&dir).ok();
    let path = dir.join("terminal.json");
    std::fs::write(&path, serde_json::to_string_pretty(&record).unwrap() + "\n")
        .expect("write evidence");
    eprintln!(
        "terminal_live: {} checks, {} failed — evidence at {}",
        checks.len(),
        failed,
        path.display()
    );

    // Cleanup: close the workspace we created so re-runs stay clean.
    let _ = Command::new("herdr")
        .arg("--session")
        .arg(&env.session)
        .args(["workspace", "close", &ws_id])
        .output();

    assert_eq!(failed, 0, "terminal_live checks failed — see {}", path.display());
}

/* ----------------- #1636 scroll/selection live leg ----------------- */

/// Issue #1636 live leg: a drag selection must keep pointing at the
/// same logical kept rows across host scroll on the real attach
/// stream. The engine viewport is a sliding window; the audited defect
/// repurposed engine rows under `pane.scroll_changed`, so the copy
/// text (`get_selection_text` — the copy chord's source, read here
/// through the mount probe) diverged after scroll-away-and-back.
/// Server truth comes from `panes[].scroll.offset_from_bottom`.
///
/// Legs: (1) select → wheel out → wheel back → text stable, with new
/// PTY output interleaved mid-sequence; (2) edge auto-scroll during a
/// held drag extends the selection through the scrolled rows.
#[test]
fn live_terminal_scroll_selection() {
    let Some(env) = live_env() else {
        eprintln!("terminal_live: HERDR_UI_LIVE_SESSION unset — skipped");
        return;
    };
    let mut record = json!({
        "issue": 1636,
        "session": env.session,
        "git_sha": git_sha(),
        "started": chrono_free_now(),
    });

    // Seed BEFORE the client attaches (corpus rule): one workspace,
    // one pane, 400 marker lines through a real PTY.
    let created = herdr_json(
        &env,
        &["workspace", "create", "--label", "l1636-live", "--no-focus"],
    );
    let ws_id = created
        .pointer("/result/workspace/workspace_id")
        .and_then(Value::as_str)
        .expect("workspace.create returned no workspace_id")
        .to_string();
    let pane_id = created
        .pointer("/result/root_pane/pane_id")
        .and_then(Value::as_str)
        .expect("workspace.create returned no root_pane.pane_id")
        .to_string();
    let seeded = Command::new("herdr")
        .arg("--session")
        .arg(&env.session)
        .args([
            "pane", "run", &pane_id,
            "for i in $(seq 1 400); do echo \"V1636S-MARK-$i-0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ\"; done",
        ])
        .output()
        .expect("fixture seed command did not start");
    assert!(seeded.status.success(), "fixture seed command failed");
    eprintln!("terminal_live#1636: session={} ws={ws_id} pane={pane_id}", env.session);

    let mut rig = Rig::new();
    rig.app
        .router_mut()
        .navigate(&ui_cpui::router::Router::workspace_hash("local", &ws_id));
    let pane_key = format!("local\u{1f}{pane_id}");

    let attached = rig.pump_until(60, "terminal mount + subscribe + data", |rig| {
        rig.mounted_keys().contains(&pane_key)
            && rig.probe(&pane_key).is_some_and(|p| {
                p.subscribed && p.rect.is_some() && p.metrics.is_some()
            })
    });
    assert!(attached, "pane never attached");
    // A false here means the fixture never reached the surface — every
    // leg below would be vacuous, so this is asserted, not recorded.
    assert!(
        rig.pump_until(30, "MARK-400 scrollback delivery", |_rig| {
            pane_read(&env, &pane_id, 500)
                .lines()
                .any(|l| l.contains("V1636S-MARK-400"))
        }),
        "MARK-400 never arrived in the pane"
    );
    rig.pump(10);

    // Click the pane center once — the real focus path — so wheel and
    // key input route to the mount like a user's first click.
    let center = rig
        .probe(&pane_key)
        .and_then(|p| p.rect)
        .map(|r| (r.x + r.w / 2.0, r.y + r.h / 2.0));
    if let Some((cx, cy)) = center {
        rig.frame(Some(&|i: &mut cpui::Input| {
            i.pointer = Some((cx, cy));
            i.pressed = true;
            i.down = true;
        }));
        rig.frame(Some(&|i: &mut cpui::Input| {
            i.pointer = Some((cx, cy));
            i.released = true;
            i.down = false;
        }));
        rig.pump(2);
    }

    // Wheel helper: `n` scroll events of `dy` px over the pane center.
    let wheel = |rig: &mut Rig, dy: f32, n: usize| {
        let pt = rig
            .probe(&pane_key)
            .and_then(|p| p.rect)
            .map(|r| (r.x + r.w / 2.0, r.y + r.h / 2.0));
        if let Some((sx, sy)) = pt {
            for _ in 0..n {
                rig.frame(Some(&move |i: &mut cpui::Input| {
                    i.pointer = Some((sx, sy));
                    i.scroll = dy;
                }));
            }
        }
    };

    // MARK-id set of a selection text — the stable identity the defect
    // breaks (engine rows get repurposed under the sliding viewport).
    let mark_ids = |text: &str| -> Vec<String> {
        text.lines()
            .filter_map(|l| {
                l.split("V1636S-MARK-")
                    .nth(1)
                    .and_then(|rest| rest.split('-').next())
                    .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
                    .map(|s| format!("MARK-{s}"))
            })
            .collect()
    };

    // MARK ids the band *should* select, derived from server-side row
    // text — ground truth the selection is judged against, not just
    // self-consistency across the scroll.
    let expected_band_ids = |rig: &mut Rig, band: &[u16]| -> Vec<String> {
        let Some(probe) = rig.probe(&pane_key) else {
            return Vec::new();
        };
        band.iter()
            .filter_map(|y| {
                probe
                    .visible_rows
                    .iter()
                    .find(|(vy, _)| vy == y)
                    .map(|(_, t)| mark_ids(t))
            })
            .flatten()
            .collect()
    };

    struct DragBand {
        ids: Vec<String>,
        text: String,
        band: Vec<u16>,
        expected: Vec<String>,
    }

    // Drag a band across `count` consecutive visible MARK rows,
    // starting/ending mid-line so edge rows are partial like a real
    // drag. Returns the ids the band covered, the committed text, the
    // band rows and the ground-truth ids those rows hold.
    let drag_band = |rig: &mut Rig, count: usize| -> Option<DragBand> {
        let probe = rig.probe(&pane_key)?;
        let rect = probe.rect?;
        let m = probe.metrics?;
        // First viewport row holding a MARK line, then `count` rows down.
        let rows: Vec<u16> = probe
            .visible_rows
            .iter()
            .filter(|(_, t)| t.contains("V1636S-MARK"))
            .map(|(y, _)| *y)
            .collect();
        if rows.len() < count {
            return None;
        }
        let top = rows[rows.len() / 3];
        let band: Vec<u16> = rows
            .iter()
            .copied()
            .filter(|y| *y >= top && *y < top + count as u16)
            .collect();
        if band.len() < count {
            return None;
        }
        let y1 = f64::from(rect.y) + f64::from(band[0]) * m.cell_h + m.cell_h * 0.5;
        let y2 =
            f64::from(rect.y) + f64::from(band[count - 1]) * m.cell_h + m.cell_h * 0.5;
        let x1 = f64::from(rect.x) + m.cell_w * 2.0;
        let x2 = f64::from(rect.x) + m.cell_w * (f64::from(m.cols.min(80)) - 2.0);
        rig.frame(Some(&|i: &mut cpui::Input| {
            i.pointer = Some((x1 as f32, y1 as f32));
            i.pressed = true;
            i.down = true;
        }));
        for s in 1..=4 {
            let t = s as f64 / 4.0;
            let x = x1 + (x2 - x1) * t;
            let y = y1 + (y2 - y1) * t;
            rig.frame(Some(&move |i: &mut cpui::Input| {
                i.pointer = Some((x as f32, y as f32));
                i.down = true;
            }));
        }
        rig.frame(Some(&|i: &mut cpui::Input| {
            i.pointer = Some((x2 as f32, y2 as f32));
            i.released = true;
            i.down = false;
        }));
        rig.pump(4);
        let text = rig.probe(&pane_key)?.selection_text.clone()?;
        let ids = mark_ids(&text);
        // The first band row is x-clipped (prefix "V1" lost) so it can
        // never yield an id; rows 1.. are full/edge width and must.
        let expected = expected_band_ids(rig, &band[1..]);
        Some(DragBand {
            ids,
            text,
            band,
            expected,
        })
    };

    let sel_text_now = |rig: &mut Rig| -> Option<String> {
        rig.pump(2);
        rig.probe(&pane_key).and_then(|p| p.selection_text.clone())
    };

    /* ---- leg 1: select → scroll out → interleaved output → back ---- */

    // Scroll up so the selection lands inside scrollback, then drag.
    wheel(&mut rig, -240.0, 6);
    assert!(
        rig.pump_until(15, "scroll offset > 0", |_rig| {
            pane_scroll_offset(&env, &pane_id).is_some_and(|o| o > 0)
        }),
        "wheel-up never moved the pane offset"
    );
    rig.pump(6);
    let offset_sel = pane_scroll_offset(&env, &pane_id);

    // The scroll report/frame pair must settle before the drag: while
    // the binding is unverified the surface suppresses pointer and
    // copy consumers by contract, so a drag started inside that window
    // would measure the suppression, not the selection.
    let settled_before_drag = rig.pump_until(80, "scroll binding settled", |rig| {
        rig.pump(1);
        rig.probe(&pane_key).is_some_and(|p| !p.scroll_suppressed)
    });

    let band = drag_band(&mut rig, 5);
    let (ids_before, text_before, _band_rows, expected_ids) = match band {
        Some(b)
            if b.ids.len() >= 4 && !b.expected.is_empty() && b.ids == b.expected =>
        {
            (b.ids, b.text, b.band, b.expected)
        }
        other => {
            let diag = rig.probe(&pane_key).map(|p| {
                json!({
                    "visible_rows": p.visible_rows.iter().take(30).collect::<Vec<_>>(),
                    "metrics": format!("{:?}", p.metrics),
                    "selection": format!("{:?}", p.selection),
                    "scroll_suppressed": p.scroll_suppressed,
                    "settled_before_drag": settled_before_drag,
                })
            });
            record["leg1"] = json!({
                "result": "setup_failed",
                "band": other.map(|b| json!({"ids": b.ids, "text": b.text.chars().take(200).collect::<String>(), "band": b.band, "expected": b.expected})),
                "probe": diag,
            });
            let dir = evidence_dir();
            std::fs::create_dir_all(&dir).ok();
            std::fs::write(
                dir.join("scroll-selection-1636.json"),
                serde_json::to_string_pretty(&record).unwrap() + "\n",
            )
            .ok();
            panic!("selection band setup failed");
        }
    };

    // MARK ids currently on screen — the viewport-exit check reads
    // these, not the recorded offset alone.
    let visible_mark_ids = |rig: &mut Rig| -> Vec<String> {
        rig.probe(&pane_key)
            .map(|p| {
                p.visible_rows
                    .iter()
                    .flat_map(|(_, t)| mark_ids(t))
                    .collect()
            })
            .unwrap_or_default()
    };

    // Scroll the selection well out of the viewport (toward the live
    // bottom), then prove it actually left: server offset moved down
    // AND none of the selected MARK rows still render.
    wheel(&mut rig, 240.0, 10);
    rig.pump(8);
    let offset_away = pane_scroll_offset(&env, &pane_id);
    let moved_out = offset_sel
        .zip(offset_away)
        .is_some_and(|(sel, away)| away < sel - 2);
    let visible_away = visible_mark_ids(&mut rig);
    let exited = moved_out && ids_before.iter().all(|id| !visible_away.contains(id));

    // Interleaved output leg: fresh PTY bytes land while the selection
    // is parked off-viewport — attach frames + scroll_changed race.
    // Both the command result and the delivery wait are asserted.
    let out_marker = format!("V1636S-OUT-{}", std::process::id() % 100000);
    let ran = Command::new("herdr")
        .arg("--session")
        .arg(&env.session)
        .args(["pane", "run", &pane_id, "echo", &out_marker])
        .output()
        .expect("interleaved output command did not start");
    assert!(ran.status.success(), "interleaved output command failed");
    let output_arrived = rig.pump_until(10, "interleaved output delivery", |_rig| {
        pane_read(&env, &pane_id, 60).contains(&out_marker)
    });
    assert!(output_arrived, "interleaved PTY output never arrived");

    // While away — after the scroll settled and output landed — the
    // committed selection text must still be the full pre-scroll text.
    // Transient suppression windows resolve once report+frame pair,
    // so wait for convergence instead of sampling one paint.
    let away_converged = rig.pump_until(20, "selection text while away", |rig| {
        rig.pump(1);
        rig.probe(&pane_key)
            .and_then(|p| p.selection_text.clone())
            .as_deref()
            == Some(text_before.as_str())
    });
    let text_away = rig
        .probe(&pane_key)
        .and_then(|p| p.selection_text.clone())
        .unwrap_or_default();
    let suppressed_away = rig
        .probe(&pane_key)
        .map(|p| p.scroll_suppressed)
        .unwrap_or(false);
    let selection_away = rig
        .probe(&pane_key)
        .and_then(|p| p.selection)
        .map(|r| format!("{:?}", r));

    // Scroll back toward the selection's offset in small steps — a
    // single large wheel burst overshoots (wheel deltas are not
    // symmetric with the scroll-out leg), so approach the recorded
    // offset instead of firing a fixed amount.
    for _ in 0..25 {
        let o = pane_scroll_offset(&env, &pane_id);
        let close = o
            .zip(offset_sel)
            .is_some_and(|(o, sel)| (o - sel).abs() <= 3);
        if close {
            break;
        }
        wheel(&mut rig, -120.0, 1);
        rig.pump(4);
    }
    rig.pump(10);
    let offset_restored = pane_scroll_offset(&env, &pane_id);
    let returned = offset_sel
        .zip(offset_restored)
        .is_some_and(|(sel, back)| (back - sel).abs() <= 3);
    let visible_back = visible_mark_ids(&mut rig);
    let reentered = ids_before.iter().all(|id| visible_back.contains(id));

    let back_converged = rig.pump_until(20, "selection text after return", |rig| {
        rig.pump(1);
        rig.probe(&pane_key)
            .and_then(|p| p.selection_text.clone())
            .as_deref()
            == Some(text_before.as_str())
    });
    let text_after = rig
        .probe(&pane_key)
        .and_then(|p| p.selection_text.clone())
        .unwrap_or_default();

    // Full-text equality — not just the MARK id set — at both the
    // away point and after return. The old defect rewrote rows, so
    // any drift fails here.
    let leg1_ok = exited
        && output_arrived
        && away_converged
        && text_away == text_before
        && returned
        && reentered
        && back_converged
        && text_after == text_before;
    record["leg1"] = json!({
        "result": if leg1_ok { "pass" } else { "fail" },
        "offset_at_selection": offset_sel,
        "offset_away": offset_away,
        "offset_restored": offset_restored,
        "viewport_exit_observed": exited,
        "offset_returned": returned,
        "rows_reentered_viewport": reentered,
        "pty_output_arrived": output_arrived,
        "text_stable_while_away": away_converged && text_away == text_before,
        "text_stable_after_return": back_converged && text_after == text_before,
        "suppressed_while_away": suppressed_away,
        "selection_while_away": selection_away,
        "text_away_sample": text_away.chars().take(160).collect::<String>(),
        "mark_ids_expected": expected_ids,
        "mark_ids_before": ids_before,
        "mark_ids_after": mark_ids(&text_after),
        "text_before_sample": text_before.chars().take(160).collect::<String>(),
        "text_after_sample": text_after.chars().take(160).collect::<String>(),
    });
    // Persist before asserting — a failed leg must still leave its
    // evidence for audit.
    let dir = evidence_dir();
    std::fs::create_dir_all(&dir).ok();
    let path = dir.join("scroll-selection-1636.json");
    std::fs::write(&path, serde_json::to_string_pretty(&record).unwrap() + "\n")
        .expect("write evidence");
    assert!(
        leg1_ok,
        "leg1 scroll-selection consistency failed — see {}",
        path.display()
    );

    /* ---- leg 2: edge auto-scroll during a held drag ---------------- */

    // Park the viewport high in scrollback, then hold a drag at the
    // bottom edge: the surface's timed edge-scroll must extend the
    // selection through the rows the host scrolls into view.
    wheel(&mut rig, -240.0, 30);
    rig.pump(10);
    let offset_top = pane_scroll_offset(&env, &pane_id);
    // same settle contract as leg 1: the drag must start outside any
    // unverified-binding suppression window
    let settled_leg2 = rig.pump_until(80, "leg2 scroll binding settled", |rig| {
        rig.pump(1);
        rig.probe(&pane_key).is_some_and(|p| !p.scroll_suppressed)
    });

    // MARK-id integer for contiguity/ordering checks.
    let mark_num = |id: &str| -> Option<u64> {
        id.strip_prefix("MARK-")?.parse().ok()
    };

    let edge = (|| {
        let probe = rig.probe(&pane_key)?;
        let rect = probe.rect?;
        let m = probe.metrics?;
        // Anchor on the topmost visible MARK row; hold the pointer on
        // the last viewport row so the edge detector arms "down".
        // x sits at column 0 so the anchor row keeps its full
        // "V1636S-MARK-" prefix and yields its id in the selection.
        let rows: Vec<(u16, String)> = probe
            .visible_rows
            .iter()
            .filter(|(_, t)| t.contains("V1636S-MARK"))
            .cloned()
            .collect();
        let (anchor, anchor_text) = rows.first()?;
        let anchor_id = mark_ids(anchor_text).into_iter().next()?;
        // Newest MARK id on screen before the drag — the edge scroll
        // must extend the selection past it.
        let max_visible = rows
            .iter()
            .flat_map(|(_, t)| mark_ids(t))
            .filter_map(|id| mark_num(&id))
            .max()?;
        let x = f64::from(rect.x) + m.cell_w * 0.5;
        let y_anchor = f64::from(rect.y) + f64::from(*anchor) * m.cell_h + m.cell_h * 0.5;
        // Edge auto-scroll arms only at/past the last grid row
        // (`row >= rows - 1`); park the held pointer one row below the
        // surface — a captured drag still receives the moves.
        let y_edge = f64::from(rect.y) + f64::from(rect.h) + m.cell_h * 0.5;
        Some((
            x as f32,
            y_anchor as f32,
            y_edge as f32,
            anchor_id,
            max_visible,
        ))
    })();

    let mut leg2 = json!({
        "result": "setup_failed",
        "settled_before_drag": settled_leg2,
        "scroll_suppressed": rig.probe(&pane_key).map(|p| p.scroll_suppressed),
    });
    if let Some((x, y_anchor, y_edge, anchor_id, max_visible_before)) = edge {
        // Drag from the anchor row down to the bottom edge and hold.
        rig.frame(Some(&|i: &mut cpui::Input| {
            i.pointer = Some((x, y_anchor));
            i.pressed = true;
            i.down = true;
        }));
        rig.frame(Some(&|i: &mut cpui::Input| {
            i.pointer = Some((x, y_edge));
            i.down = true;
        }));
        // Hold at the edge: ~2.5 s of frames drives the timed ticks.
        let mut scrolled = false;
        for _ in 0..100 {
            rig.frame(Some(&|i: &mut cpui::Input| {
                i.pointer = Some((x, y_edge));
                i.down = true;
            }));
            if offset_top
                .zip(pane_scroll_offset(&env, &pane_id))
                .is_some_and(|(top, o)| o < top)
            {
                scrolled = true;
                break;
            }
        }
        rig.pump(6);
        rig.frame(Some(&|i: &mut cpui::Input| {
            i.pointer = Some((x, y_edge));
            i.released = true;
            i.down = false;
        }));
        rig.pump(4);
        // Wait for the committed text to converge — transient
        // suppression windows resolve once report+frame pair.
        let _ = rig.pump_until(20, "edge selection text", |rig| {
            rig.pump(1);
            rig.probe(&pane_key)
                .and_then(|p| p.selection_text.clone())
                .is_some_and(|t| !t.is_empty())
        });
        let text_edge = sel_text_now(&mut rig).unwrap_or_default();
        let ids_edge = mark_ids(&text_edge);
        // Contract: the anchor row keeps its id at the head, the range
        // is contiguous MARK rows, and the tail reaches rows that were
        // not visible before the edge scroll (extension, not just a
        // non-empty read).
        let nums: Vec<u64> = ids_edge.iter().filter_map(|id| mark_num(id)).collect();
        let contiguous = nums.len() == ids_edge.len()
            && nums.windows(2).all(|w| w[1] == w[0] + 1);
        let anchor_kept = ids_edge.first() == Some(&anchor_id);
        let extended = nums.last().is_some_and(|last| *last > max_visible_before);
        let leg2_ok = scrolled && contiguous && anchor_kept && extended && nums.len() >= 3;
        leg2 = json!({
            "result": if leg2_ok { "pass" } else { "fail" },
            "offset_before": offset_top,
            "offset_after": pane_scroll_offset(&env, &pane_id),
            "edge_scroll_observed": scrolled,
            "anchor_mark_id": anchor_id,
            "max_visible_mark_before": max_visible_before,
            "mark_id_count": ids_edge.len(),
            "mark_ids_head": ids_edge.iter().take(4).collect::<Vec<_>>(),
            "mark_ids_tail": ids_edge.iter().rev().take(8).collect::<Vec<_>>(),
            "range_contiguous": contiguous,
            "anchor_kept": anchor_kept,
            "extended_past_pre_drag_viewport": extended,
            "settled_before_drag": settled_leg2,
            "text_sample": text_edge.chars().take(160).collect::<String>(),
        });
    }
    record["leg2_edge_scroll"] = leg2;

    let dir = evidence_dir();
    std::fs::create_dir_all(&dir).ok();
    let path = dir.join("scroll-selection-1636.json");
    std::fs::write(&path, serde_json::to_string_pretty(&record).unwrap() + "\n")
        .expect("write evidence");
    eprintln!("terminal_live#1636: evidence at {}", path.display());

    let _ = Command::new("herdr")
        .arg("--session")
        .arg(&env.session)
        .args(["workspace", "close", &ws_id])
        .output();

    assert_eq!(
        record["leg1"]["result"].as_str().unwrap_or("fail"),
        "pass",
        "leg1 scroll-selection consistency failed — see {}",
        path.display()
    );
    assert_eq!(
        record["leg2_edge_scroll"]["result"].as_str().unwrap_or("fail"),
        "pass",
        "leg2 edge-scroll failed — see {}",
        path.display()
    );
}

fn chrono_free_now() -> String {
    // No chrono dep in this test crate — seconds since epoch is enough
    // for evidence ordering.
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().to_string())
        .unwrap_or_default()
}

/* ------------------------------ helpers ------------------------------- */

fn git_sha() -> String {
    std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".into())
}
