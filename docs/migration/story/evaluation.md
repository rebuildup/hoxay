# Story evaluation — multi-axis conformance (issue #914, program #908)

The evaluator (`scripts/story/evaluate-axes.py`) pairs `herdr-t3/story-evidence`
v1 records from the Web runner (`adapter: "web"`) and the CPUI Native Story
Runner (`adapter: "cpui"`) and judges **eight independent axes**. No axis may
pass silently: each emits `PASS` / `FAIL` / `UNVERIFIED` with the evidence it
used, and `UNVERIFIED` is never collapsed into `PASS`. Mean image similarity
alone never decides a story — Pixel is one axis among eight.

## Evidence schema v1 extensions (additive)

Both runners now emit, per story × case × theme record:

| field | content |
|---|---|
| `observed.nodes[]` | full semantic node dump `{role,label,bounds}` (was counts only) |
| `observed.text` | rendered text content |
| `tokens` | resolved design tokens: Web leg = CSS custom properties normalized to sRGB via a canvas pixel read-back (`#rrggbb` / `rgba(...)`); CPUI leg = `tokens_json()` mirroring `src/index.css` |
| `assets` | `{icon, svg, img}` element counts under the story root |
| `perf.frame_ms` | Web leg: median of 5 block means of 300 forced style+layout recalcs each (`forced-reflow-blockmedian-of-5x300`, deterministic — headless Chrome paces BeginFrames at the display interval and Chrome ≥132 removed `HeadlessExperimental.beginFrame`, so no unthrottled full-frame metric exists). CPUI leg: median wall time of `ctx.frame` over 7 warm frames (`ctx.frame-median-of-7`), measured on a `--release` build — the debug rasterizer costs ~10× more per damaged pixel (unoptimized per-pixel blends), which is not representative of the shipping product; geometry/pixel/interaction evidence is profile-independent. `perf.raf_median_ms` (Web) is a vsync diagnostic only |

## Axes

| axis | compares | verdict rule |
|---|---|---|
| asset | `assets` counts per key | equal → PASS, differ → FAIL, field absent → UNVERIFIED |
| token | `tokens` per key | per-channel Δ ≤ 3/255 (premultiplied for α<1), α Δ ≤ 0.01, `radius` ±0.5px; any diff → FAIL; unresolvable → UNVERIFIED |
| geometry | bounds of nodes paired by (role,label) | |Δ| ≤ max(4px, 5%) position, max(2px, 5%) size; any violation → FAIL; no pairs → UNVERIFIED |
| structure | multiset of (role,label) over semantic roles | identical → PASS, any only-on-one-leg node → FAIL |
| pixel | `captures.initial` PNGs | mean abs diff ≤ 8.0 and changed-pixel fraction ≤ 0.02 (the #802 `compare-evidence.py` recorded baseline); heatmap `.diff.png` written next to results |
| semantic | every `ok`/`*_ok` leaf inside `expect` | all equal and true → PASS; mismatch or false → FAIL; no expect → UNVERIFIED |
| interaction | `actions[]` signatures (action/delivered/matched/then_ok) | identical and all delivered → PASS; else FAIL; no actions → UNVERIFIED |
| performance | `perf.frame_ms` + `perf.method` | both legs must emit; each leg gated on its own measured-baseline budget (Web 0.25ms, CPUI 2.0ms — re-derived 2026-12 on the --release baseline: web median 0.021 / max 0.186, cpui release median 0.013 / max 1.13 (debug-build raster was ~10x slower per damaged pixel and is not the shipping configuration); the original seed-14 derivation of web 0.1ms predated the surface stories, see `evaluate-story-axes.py`); cross-leg ratio recorded for information only because the metrics cover different pipeline stages; missing → UNVERIFIED, over budget → FAIL |

Semantic roles exclude layout/text primitives (`div`, `span`, …) and
AccessKit `Label` nodes (no DOM-role equivalent); text coverage stays with
the Semantic axis. Label matching truncates at 120 chars on both legs
(Web `labelOf` behavior).

## Running

```bash
# regenerate evidence (Web needs vite+Chrome; CPUI is pure Rust)
bun harness/story/run-web.ts --out harness/story/evidence/web
cargo run --release -p ui-cpui --bin ui-story-runner -- --out harness/story/evidence/cpui

python3 scripts/story/evaluate-axes.py \
  --web harness/story/evidence/web \
  --cpui harness/story/evidence/cpui \
  --out harness/story/evidence/eval
```

Output: `<out>/<tag>.axes.json` per pair + `<out>/summary.json`
(`herdr-t3/story-eval` v1) + `.diff.png` heatmaps. Exit code is always 0 —
verdicts are data; CI gating is a later decision (same posture as
`check-port-ledger.ts` report mode).

## Fault injection (self-proof)

`--inject-fault` modes on both runners produce evidence that must FAIL the
corresponding axis when evaluated against the *other* leg's normal run:

| fault | expected axis signal |
|---|---|
| `drop-first-role-node` | structure/semantic/text FAIL (node removed before observe) |
| `drop-first-asset` | asset FAIL (one icon/svg/img removed) |
| `inflate-first-node` | geometry (+pixel) FAIL (40px padding injected) |
| `drop-first-action` | interaction FAIL (actions recorded undelivered) |

Measured records live under `harness/story/evidence/*-fault*/` paired with
`eval-<leg>-vs-<leg>/` summaries (see the #914 PR for the run table).

## Port ledger three-way extension

`docs/migration/ledger/port.json` is `schema_version: 3`: entries may carry a
`cpui` leg (`paths`, `source_sha`, `status: not-started|ported|evaluated`,
`comparison` mirroring the GPUI leg with `cpui_sha`). Absent `cpui` =
not-started. `check-port-ledger.ts` validates the block and reports CPUI
path drift the same way as the GPUI leg; `--self-test` unchanged.

## Known limits (recorded, not hidden)

- **Geometry FAILs are real and root-caused** (#936, corrected #939):
  SFNS.ttf does load — vendored cpui-render applies the opsz variation
  axis per render size and, since #939, the font's `trak` tracking
  table; measured advances now match a CoreText `CTLine` of the same
  font to ~0.001px (e.g. "Two agents finished their runs." @16px =
  222.1484 both ways). Exact-width line breaking in vendored cpui
  (`Context::wrap_texts`, PATCH.md sixth addition) removed the last
  wrap divergence. Residual sub-pixel differences are
  swash-vs-CoreText antialiasing on glyph edges. Recorded as open diff
  `theme-tokens.font-metrics` in `port-ledger.json`. Tolerances are
  first-pass recorded values; widening them requires a `diffs[]`
  entry, not silent adjustment.
- **Pixel is coarse**: whole-image mean/changed-fraction; per-region and
  font-rasterization-aware diffing is future work. Capture PNGs are
  gitignored (`harness/story/evidence/**/*.png`), so regenerating from
  the committed corpus yields pixel UNVERIFIED for every pair — the
  axis only judges when local captures exist (regenerated 2026-12-16,
  #1451; the earlier PASS 544 / FAIL 108 totals came from uncommitted
  captures at `41ccef52`). The historical FAILs —
  `surface.handoffs__mutation-{delegate,execute}` dark/light,
  `surface.mcp__ready` dark/light and `surfaces.textgen__ready-full__light`
  (changed_fraction 0.021–0.025 vs 0.02, mean_abs_diff well under the
  8.0 gate) — sit at the recorded approximation floor: dialog cases
  lose the Web `backdrop-filter` blur (sharp underlying glyphs show
  through the glass), the rest are swash-vs-Skia/CoreText
  antialiasing plus 1–3px cumulative line-box drift on lines with
  inline `<code>`/badge runs (#936 `theme-tokens.font-metrics`).
  `surfaces.textgen__ready-full` moved to PASS once `trak` tracking
  and exact-width wrapping landed.
- **Geometry pairing sanity (#936)**: duplicate `(role,label)` keys pair
  greedily in document order — verified stable because both legs emit
  nodes in the same order with identical multiplicity (e.g. 8×
  `status/Loading` in `ui.spinner__sizes-by-tone`). The 120-char label
  truncation is applied symmetrically on both legs and currently only
  touches non-semantic `div` nodes; two distinct semantic labels sharing
  a 120-char prefix would collide — no such case exists in the seed
  corpus, revisit if longer labels appear.
- **Interaction**: 136 pairs PASS / 0 FAIL / 516 UNVERIFIED in the
  regenerated 652-pair corpus (#1451, 2026-12-16; supersedes the older
  #939-era 152/2/244 count). The
  UNVERIFIED pairs are static display primitives (badges, skeletons,
  separators, icons, loading rows) with no interactive target on either
  leg; `scripts/story/plan-actions.py` picked `click`/`type`/`hover`
  targets only where both legs observe identical match counts.
- **Performance** compares per-leg budgets, not a cross-leg ratio: the Web
  metric is DOM style+layout recalc while CPUI's is the full CPU frame
  pipeline, so they are not the same quantity. Budgets are regression
  gates derived from the measured baseline — re-derived from the full
  208-pair suite on 2026-12-02 (issue #939); a real like-for-like frame
  metric needs an unthrottled frame source (e.g. a CDP BeginFrame
  replacement or native-side timing).
- **Asset** currently only sees `svg.lucide`/`svg`/`img` counts; CPUI icon
  assets are counted per painted glyph (`MountCx::assets_icon`). Stories
  without icons PASS trivially — icon coverage per `icon.json` is
  wired at the component level, not yet per-story.
