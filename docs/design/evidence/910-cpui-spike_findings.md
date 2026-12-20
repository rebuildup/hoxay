# CPUI spike findings — issue #910 (program #908)

Date: 2026-12-01. Host: macOS (Apple Silicon, arm64), rustc/cargo 1.100.1.
Pin: `cpui = "=0.1.2"` (crates.io, Apache-2.0, rust-version 1.89).
Upstream: <https://github.com/DEEIX-AI/cpui> (`dev` branch at time of
writing; repo created 2026-11-28, v0.1.x series — API explicitly
"settled" for 0.1.0 per `docs/roadmap.md`, but pre-1.0).

Reproduce: `cd spikes && cargo run --release -- <outDir>` (offscreen
driver) and `cargo run --release --bin window` (real window).

## Verified on macOS

| Area | Result | Evidence |
| --- | --- | --- |
| Offscreen headless render | `Offscreen::new(w,h,scale)` + `Context::frame` produces `Snapshot` pixels (0xAARRGGBB). 800×700 logical @2x → 1600×1400 px. No window needed. | `spikes/src/main.rs`, frame*.ppm |
| Semantic tree | `ctx.accessibility().nodes` exposes accesskit `NodeId`/`Role`/`label`/`bounds` for every widget — directly usable as the Structure/Geometry/Semantic axis of the conformance program. | a11y dumps in spike output |
| Input injection | `ctx.input.pointer/pressed/released/down`, `keys: Vec<Key>`, `text`, `preedit`, `preedit_cursor`, `scroll` are drivable without a OS event loop. Click on button node flipped label "Clicked 0"→"Clicked 1". | spike output |
| IME (model level) | `preedit`+`preedit_cursor` accepted; `FrameOutput.ime`/`ime_area` reported (`ime=true`, caret rect returned). Real OS IME composition NOT tested. | spike output |
| Custom draw (terminal cell grid) | `ui.canvas(...).paint(|p| ...)` painter supports `rect`, `rounded`, `text(Font, at, text, color)`, `pixels`, `icon`, `line`, `circle`. A 40×12 cell grid with per-cell bg + styled glyphs + CJK/emoji row rendered correctly (pixel-verified: expected fg/bg colors present). | frame3.ppm pixel check |
| Text/CJK shaping | `日本語テキスト`, `変換中文字`, `日本語🎉 combined` rendered via swash; no tofu observed in pixel samples. Complex-script bidi supported upstream (`Direction::of`, `text_line`). | frame*.ppm |
| Real window | `cpui::run(Options, app)` opened an 800×632 window (CGWindowList id 7125); `screencapture -l` shows rendered dark theme + antialiased text (1310 distinct colors). Process idle ~0% CPU, RSS ~97 MB at rest. | `window-macos.png` |
| Frame cost (offscreen) | 200 full frames incl. cell-grid canvas + text input churn: **0.26 ms/frame avg** on this host. Damaged-area reporting (`FrameOutput.damaged`) available for partial redraws. | spike stdout |

## NOT verified (explicit gaps)

- **Windows 11 leg** — not run: this spike executed on a macOS dev host
  only and no Windows machine/CI leg was attached to the ticket. The
  repo's `windows-latest` CI lane (#744) is the designated place for the
  Windows leg; upstream claims Windows 10+ verified, but that must be
  re-verified on the project's Windows path before any product port
  (#744 territory).
- **Real OS IME** — only `Input::preedit` injection was exercised. Candidate
  window anchoring on macOS/Windows with a live IME is unverified (CPUI
  exposes `ime_area`; platform integration quality unknown).
- **Clipboard** — `FrameOutput.clipboard` exists; copy/paste round-trip
  untested.
- **Scroll/wheel & drag** — `Input.scroll/scroll_x` fields exist; terminal
  scroll-follow behavior untested.
- **Terminal-scale perf** — cell-grid was 40×12 toy. ghostty-vt cell-grid
  repaint rates (100k-row scrollback claims are upstream's, not ours)
  unmeasured.
- **State ownership / retained mode** — CPUI is immediate-mode; how app
  state (bridge projections, drafts) maps is a design question for #911+.
- **Window chrome integration** — hoxay needs ADR-0008 shell controls
  (titlebar/traffic-light avoidance); CPUI window chrome API surface not
  yet evaluated.
- **Theming/token mapping** — `Theme` (colors/sizes, light/dark, gray
  scales, motion) exists; mapping T3 tokens is #911/#914 work.
- **crates.io vs git pin** — spike used crates.io `=0.1.2`; upstream
  development is fast-moving. Pin policy decision belongs to #909.

## Implications for #908 M1

- Headless story runner is **feasible and first-class**: `Offscreen` +
  `Context` + injected input + a11y tree covers render / input / state /
  capture without a window — arguably stronger than the GPUI
  `TestAppContext` path (which cannot rasterize).
- The a11y tree gives semantic assertions (role/label/bounds) for free —
  aligns with the "Semantic/Structure axes independent of pixels" rule.
- Canvas painter is sufficient for a CPU terminal surface; no GPU content
  embedding needed for cell-grid text. Complex scripts (bidi, marks) are
  handled by `cpushaping`/`text_line` — verify against ghostty-vt's
  cell-accurate requirements during porting.
- Risk: project is 3 days old at spike time; API may churn. Mitigation:
  exact-version pin + vendoring decision deferred to #909 ADR.
