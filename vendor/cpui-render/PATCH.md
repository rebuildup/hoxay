# cpui-render 0.1.2 local patch (hoxay #939 / #908 CPUI migration)

Vendored crates.io cpui-render 0.1.2 (Apache-2.0, LICENSE and NOTICE
included), selected via `[patch.crates-io]` to add size-dependent
optical-size (`opsz`) variation support.

## What changed

`Face::coords_for(size)` and `Face::opsz_coord(size)` in
`src/text/font/face.rs`: the face's normalized variation coordinates
with the `opsz` axis pinned to the render size, and just the `opsz`
coordinate for cache keys. `opsz` normalization goes through swash's
`Variation::normalize`, so the font's `avar` remapping is honored (SF
Pro's `avar` is non-linear in the 17–28 range our UI text occupies).
The normalizer owns an `Arc` clone of the font data and rebuilds the
`FontRef` per call; `Face` stays self-contained with no borrowed
lifetimes.

Call sites:

- `src/text/line.rs` — `shape_clusters` gained an `opsz_size` parameter
  separate from the scaler size. Complex-script fragments shape at the
  real pixel size, so `opsz_size == size`. `WordCache::get` shapes
  left-to-right words in font units at scaler size 0 (advances scale
  linearly by `size/upem` at placement) but now passes the real render
  size as `opsz_size`, and mixes `face.opsz_coord(size)` into the cache
  key — words sharing an `opsz` coordinate share a shape, everything
  else is unchanged for fonts without `opsz`.
- `src/text/glyphs.rs` — font metrics, per-glyph advance cache, glyph
  rasterization scaler, emoji unit shaping.

## Why

CoreText — and therefore Chrome/Electron, the appearance reference —
sets `opsz` from the rendered size. Variable fonts such as SF Pro draw
optically smaller (wider tracking, sturdier stems) below their default
`opsz` (28 for SFNS). swash leaves `opsz` at the font default, so CPUI
text measured ~10–15% narrower than the Web leg on shrink-wrap text.
That gap drove most `geometry` FAILs across the story suite (tracked as
`theme-tokens.font-metrics`, #936). With this patch, measured advances
match a CoreText `CTLine` measurement of the same font within ~1–2%.

## `trak` tracking (added for #939)

`Face` also parses the font's `trak` table once at open
(`Trak::parse` in `src/text/font/face.rs`): the horizontal `TrackData`,
the track entry nearest normal (track 0 — SF Pro's entries are Tight /
Normal / Loose), the per-size point table and the FUnit values. Sizes
interpolate linearly and extrapolate past the ends, per Apple's spec;
`unitsPerEm` comes from `head`.

`Face::tracking(size)` returns the per-glyph advance adjustment in
logical pixels (`FUnits × size / upem`). It is applied at the two
advance choke points, matching CoreText's "same adjustment to every
glyph":

- `src/text/glyphs.rs` `glyph_advance` — the per-character measure /
  caret / `fill_advances` path.
- `src/text/line.rs` `place_clusters` — the shaped-word and complex
  text path (`pen += advance * scale + track` per placed glyph).

With `trak` applied, `surfaces.textgen__ready-full` pixel moves from
FAIL (changed_fraction ~0.025) to PASS; `surfaces.mcp__ready` remains
the recorded raster-floor FAIL (swash vs CoreText glyph antialiasing,
not advance error). Sites intentionally untouched: `compute_metrics`
`cell` (a standalone font metric, and `SFNSMono` has no `trak` anyway),
`sequence_advance`'s emoji path (emoji fonts carry no `trak`), and the
unit-space classification helpers listed below.

Sites intentionally left on `face.coords` (font default `opsz`):
size-independent unit-space ratios and classifications —
`squeeze.rs` blank-half detection (6% slack absorbs the difference),
`ligature.rs` glyph-ID comparison, `font.rs` italic advance ratio,
`line.rs` units-per-em, `outline.rs` em-space synthetic bold/italic
cache. These have no render size in scope; the residual error is well
inside their existing tolerances.

## Caveats

- `opsz` is fed the same `size` value the scaler uses (pixels). A
  CoreText cross-check (`CTLine` on SFNS.ttf) shows remaining deltas of
  ~1–2%; with `trak` applied the story-suite text geometry matches the
  Web leg, so no px→pt factor is needed.
- `opsz_coord` rebuilds the swash `FontRef` and re-reads `fvar`/`avar`
  per call; it runs once per shaped word per frame. Measured cost on
  `surfaces.textgen` ready-full is ~2.1 ms/frame (budget 3.0), up from
  ~1.7 ms — acceptable, but a per-face normalized-coord cache is the
  optimization if it grows.
- Named instances keep their other axes; only `opsz` follows the render
  size, matching CoreText behavior.

Manifest note: the published crate ships no tests/examples; the
vendored `Cargo.toml` only gained an empty `[workspace]` table so the
crate is not absorbed into the hoxay workspace. `Cargo.toml.orig` keeps
the published manifest.

Upstream report: <https://github.com/DEEIX-AI/cpui/issues/73>.
Remove this patch when upstream cpui-render applies `opsz` per render
size.

## hoxay patch — `Renderer::is_active` window-state query (issue #954)

`Renderer` stores the `set_foreground`/`set_occluded` flags (previously
write-only side effects feeding Apple idle-buffer purgeable) and
exposes `is_active()` = `foreground && !occluded`. cpui's `Ui`
(`vendor/cpui`, eighteenth PATCH.md entry) delegates `window_active()`
to it. hoxay's toast auto-dismiss port needs the web's
`document.visibilityState === "visible" && document.hasFocus()`
analogue to pause `dismissAfterVisibleMs` budgets while the window is
unfocused or fully covered.

## hoxay patch — macOS mono stack order + `Metrics::line_height` (issue #1015)

Two common-foundation changes for Electron↔CPUI terminal parity:

- `text/font/candidates/apple.rs`: `defaults()` mono candidates now lead
  with `Menlo.ttc` (SFNSMono/Monaco remain fallbacks). The canonical
  `--font-mono` stack (`ui-monospace, "SF Mono", …, Menlo, …`) resolves
  to Menlo in Chromium on macOS — "SF Mono" never matches the ".SF NS
  Mono" family — so the web leg's terminal advance is Menlo's
  1233/2048 em (7.8267px @13px), not SF Mono's 8.036px. This also
  corrects the cols/rows/winsize the terminal reports to herdr.
- `text.rs` + `text/glyphs.rs`: `Metrics` gains `line_height`, the
  font's recommended line box — OS/2 typo metrics when the font sets
  `USE_TYPO_METRICS` (fsSelection bit 7), else `ascent + descent +
  leading`. This is the height a browser reports for
  `line-height: normal`; hoxay's terminal measure probe floors it to
  reproduce the canonical DOM probe's whole-pixel cell height
  (Menlo @13px → 15px).

## hoxay patch — glyph ink box `FontSystem::ink_box` (issue #1015)

`GlyphCache::ink_box`/`FontSystem::ink_box` (`text/glyphs.rs`,
`renderer.rs`) return the union of the scaled outline bounds of a text
run as `(ascent, descent)` from the baseline — the same value a canvas
`measureText(...).actualBoundingBoxAscent/Descent` probe reports.
hoxay's terminal scene centers each line box on the "Mg" ink box (the
canonical `src/lib/ghostty/canvas/scene.ts` `baselineFor` contract), not on
font ascent/descent; without it every terminal baseline sat ~1.2px low
at 13px Menlo. Styles share the upright face's box, matching a browser
font string measured without a weight; `(0, 0)` when the face or
glyphs have no outlines.

## hoxay patch — rounded backdrop blur for Pen context menus (#1381)

`Frame::rounded_backdrop_blur` applies the existing Gaussian approximation
within the rounded shape. `Renderer::backdrop_blur_next_frame` registers
the sampling region for damage, including when presentation switches
buffers. Redraws that touch the sampling region repaint it together,
so the filter samples the current backdrop instead of the previous
frame's glass or text.

## hoxay patch — bundled monospace italic (#1016)

For an embedded monospace primary, choose a same-family italic from its
configured embedded font list. The existing advance check still applies
before the renderer uses the italic in terminal cells.

## Raised shell materials (#1403)

Reuse the #1015 rounded top inset renderer and shadow span blender.
The inset blends the mask difference at the top edge without drawing
outside the rounded rectangle. The shadow body uses constant-opacity
spans where the distance to the rounded edge cannot vary along the row.

`Frame::inner_border` paints a border with a distinct bottom width. It
blends the difference between the outer shape and the inset shape in one
pass, preserving the existing fill and continuous corners when the
stroke is translucent.

## hoxay patch — Windows CJK Ext-B system fallback (issue #1341)

`text/font/candidates/windows.rs`: `font_for_char` gains a CJK Unified
Ideographs Extension B arm (`U+20000..=U+2A6DF`) returning
`simsunb.ttf`/`mingliub.ttc`. The Windows fallback chain (msyh.ttc,
simsun.ttc, segoeui, arial, seguisym, seguiemj) covers none of Ext-B —
simsun.ttc carries zero Ext-B codepoints — so every Ext-B scalar
rendered as .notdef on Windows while macOS found a system font via
CoreText. `simsunb.ttf` (SimSun-ExtB, ~42.7k Ext-B codepoints) and
`mingliub.ttc` ship with Windows and are picked first-present, same as
the other script arms. CJK Compatibility Ideographs Supplement
(`U+2F800..=U+2FA1F`) remains uncovered — neither companion font
carries it.
## hoxay patch — `Frame::damage` per-pass repaint rect (issue #1236)

`Frame` gains a `damage: Option<Rect>` field and a public `damage()`
accessor (`draw/frame.rs`). The renderer's partial-damage path
(`render/renderer.rs`) repaints once per declared damage rectangle
with the canvas already clipped to it; each pass now records that
rectangle on the `Frame` it hands to the paint callback. `None` means
the pass covers the whole window — either no damage was declared or
the declared area exceeded the partial-repaint limit. Paint callbacks
can intersect `frame.damage()` with `frame.bounds()` to skip work —
shaping, blits, opacity stacks — that cannot produce visible pixels.
This is what lets hoxay's terminal painter skip off-band `fill_text`
ops instead of paying shaping cost for rows that are not repainting.

## hoxay patch — emoji presentation gate for symbol fallback (issue #1540)

`text/fonts/font.rs`, `text/shaping/line.rs`: characters with
`Emoji=Yes` but `Emoji_Presentation=No` (U+23FA, U+26A0, U+25B6,
U+2699, …) no longer resolve to the color emoji font. `Fonts::resolve`
kept the emoji slot inside every family's fallback `chain`, so the
prepend reserved for `emoji::presentation` characters was bypassed:
any symbol the chain's earlier fonts lacked fell through to Apple
Color Emoji / Segoe UI Emoji and drew in color. The slot is now
filtered out of the scan for non-presentation characters,
`system_font_for` rejects a system pick whose file is the file the
emoji slot opened (CoreText picks the color font for many symbols),
and the shaped-line `pieces` "kept" rule no longer holds such a
symbol inside an emoji piece of a mixed run. VS16 sequences still
compose in the emoji font through `GlyphCache::shaped`/`emoji_face`,
and VS15 keeps text presentation. Symbols land on monochrome
fallbacks (Apple Symbols on macOS), preserving ANSI color and cell
width. The same logic exists upstream in cpui-render 0.1.2.

## Repository conformance adjustments (guard 0.1.4, hoxay #1232)

- `README.md` renamed to `README.upstream.md` (AG-DOC-002: only the
  repository root may carry a `README.md` basename). Content unchanged.
