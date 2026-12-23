# ui-kit token audit (issue #804, program #801)

> **Status note (ADR-0043, #1309):** point-in-time audit of the
> Electron token source. For the CPUI product the token *values and
> roles* canonical is the Pen `Variables` set
> (`../cpui/pen-canonical.md` §3); this audit remains the record of how
> `ui-kit`/`tokens.rs` roles were derived and which Electron properties
> were adopted/rejected. The extracted Pen variable set and its
> per-variable disposition against `tokens.rs` live in
> `pen-token-audit.md` (#1016).

Inventory of every custom property defined in `web/src/index.css` (the
Electron canonical token source) with its disposition for
`crates/ui-kit`. Roles are what the contract pins; literal values are
resolved once at the token boundary (`tokens.rs`), matching the
`ui-shell@1` contract.

Theme structure in `web/src/index.css`:

- `:root` — metrics + light palette, `@variant dark` — dark palette.
- `[data-app-sidebar]` — sidebar-scoped palette override (applied by
  `AppShell.tsx`); diverges from the global dark palette.
- `:root` stage-art block — decorative art palette, **unreferenced in
  hoxay `src/`** (dead port from t3code).
- `:root[data-appearance="ghostty"]` — ghostty appearance mode;
  deferred to #807.

Disposition legend: **adopt** (added to `Palette` in this change),
**adopt-N** (accepted, lands with the named ticket), **reject** (CSS
internal — alias layer, bridge var, or mechanism with no GPUI role).

## Color roles — semantic (`:root` / `@variant dark`)

| CSS role | Light | Dark | Disposition |
| --- | --- | --- | --- |
| `--background` | zinc-25 `oklch(99.2%)` ≈ `#fcfcfc` | `#000` | adopt (corrected: was `#fafafa`) |
| `--foreground` | zinc-900 `#18181b` | neutral-100 `#f5f5f5` | adopt |
| `--card` / `--card-foreground` | `#fff` / zinc-900 | `color-mix(neutral-950 97%, white)` ≈ `#111111` opaque / neutral-100 | adopt (corrected: was 97%-alpha hsla) |
| `--popover` / `--popover-foreground` | `#fff` / zinc-900 | = card / neutral-100 | adopt (corrected with card) |
| `--primary` / `--primary-foreground` | `oklch(0.488 0.217 264)` ≈ `#1b4ed8` / white | `oklch(0.571 0.21 264)` ≈ `#346bf1` / white | adopt (corrected: was indigo `#4f46e5`/`#6366f1` — wrong hue) |
| `--secondary` / `--secondary-foreground` | zinc-50 `#fafafa` / zinc-800 `#27272a` | white 3% / neutral-100 | adopt |
| `--muted` / `--muted-foreground` | zinc-50 / **zinc-800 `#27272a`** | white 3% / neutral-400 `#a3a3a3` | adopt (corrected: light muted-foreground was zinc-500) |
| `--accent` / `--accent-foreground` | zinc-100 `#f4f4f5` / zinc-900 | white 4% / neutral-100 | adopt |
| `--destructive` / `--destructive-foreground` | = `--error` / = `--error-foreground` | same | adopt (alias of error; kept for existing callers) |
| `--border` / `--input` / `--ring` | zinc-200 / zinc-300 / primary | white 8% / white 11% / primary | adopt |
| `--placeholder` | zinc-500 `#71717a` | zinc-500 (not overridden) | adopt |
| `--secondary-label` | = muted-foreground `#27272a` | = muted-foreground `#a3a3a3` (sidebar scope: `#8f8f8f`) | adopt + `sidebar_secondary_label` |
| `--icon-muted` | zinc-500 `#71717a` | zinc-500 (not overridden) | adopt |
| `--message-surface` / `--message-foreground` | `mix(zinc-200 55%, zinc-100)` ≈ `#ebebed` / foreground | `mix(neutral-950 92%, white)` ≈ `#1e1e1e` / foreground | adopt |
| `--message-action` / `-foreground` / `-hover` | primary / primary-foreground / `mix(primary 90%, background)` ≈ `#325fdc` | same / `#2f60d9` | adopt |
| `--error` / `--error-foreground` / `--error-surface` | red-500 `#ef4444` / red-700 `#b91c1c` / error 8% | `mix(red-500 90%, white)` ≈ `#f15757` / red-400 `#f87171` / error 16% | adopt |
| `--tool-error-icon` | = error | `#fca5a5` | adopt |
| `--warning` / `--warning-foreground` / `--warning-surface` | amber-500 `#f59e0b` / amber-700 `#b45309` / warning 8% | amber-500 / amber-400 `#fbbf24` / warning 16% | adopt (surface added) |
| `--info` / `--info-foreground` | blue-500 `#3b82f6` / blue-700 `#1d4ed8` | blue-500 / blue-400 `#60a5fa` | adopt |
| `--success` / `--success-foreground` | emerald-500 `#10b981` / emerald-700 `#047857` | emerald-500 / emerald-400 `#34d399` | adopt |
| `--update` / `--update-foreground` | = primary / = primary | = primary / blue-400 `#60a5fa` | adopt |
| `--guest` / `--guest-foreground` / `--guest-surface` | fuchsia-500 `#d946ef` / fuchsia-600 `#c026d3` / `mix(guest 14%, message-surface)` ≈ `#e8d4ed` | fuchsia-500 / fuchsia-300 `#f0abfc` / ≈ `#38243b` | adopt |
| `--surface-raised` | card 20% (white @20%) | `mix(neutral-950 97%, white)` ≈ `#111111` | adopt |
| `--sidebar` / `--sidebar-foreground` | zinc-50 / zinc-900 | **#000 / #f1f3f7** (sidebar scope) | adopt (corrected dark values) |
| `--sidebar-muted-foreground` | zinc-800 | `#a3a3a3` | adopt |
| `--sidebar-control-surface` | zinc-100 `#f4f4f5` | sidebar-scoped `--muted` = `#0a0a0a` | adopt (corrected) |
| `--sidebar-row-hover` / `-active` / `-selected` | zinc-25 `#fcfcfc` / white / white | `mix(fg 8/11/7%, transparent)` on `#f1f3f7` | adopt (corrected: light hover was `#f4f4f5`, dark used global accent) |
| `--sidebar-border` | zinc-200 | white 8% | adopt |
| `--sidebar-stage-fade` / `--stage-fade` | = sidebar | = card `#000` | adopt as `sidebar_stage_fade` |
| `--sidebar-icon-color` | `mix(sidebar-muted-fg 85%, sidebar)` ≈ `#474749` | `mix(#a3a3a3 85%, #000)` | adopt |
| `--app-chrome-background` | = background | = background | reject — pure alias |
| `--toolbar-background` / `-foreground` / `-border` / `-control` / `-control-foreground` / `-control-hover` | background / foreground / border / popover / foreground / accent | same | reject — aliases of adopted roles; #805 consumes the roles directly |
| `--app-scrollbar-width` | 6px | 6px | adopt (`metrics.rs`) |
| `--app-scrollbar-thumb` / `-hover` | `#d9d9d9` / `#bfbfbf` | white 36% / 45% | adopt |
| `--stage-art-*` (11 colors) | oklch art palette | 3 dark overrides | reject-for-now — defined but **unreferenced in hoxay `src/`**; adopt only if a surface needs stage backdrop art |
| `--surface-grain` / `--surface-grain-size` | SVG noise data URI / 256px | same | adopt-N (surface ticket that needs grain) |
| `--ghostty-*` sourced roles | n/a | n/a | defer #807 — ghostty appearance mode redefines the whole palette |

## `--color-*` / `--contrast-*` bridge layer

The `@theme inline` block maps `--color-<role>` → `--contrast-*` →
semantic vars so Tailwind utilities and dark/light/compact variants
resolve. These are CSS-internal aliases, not roles — **reject** all
(~120 vars). GPUI consumes the resolved semantic roles above.

## Typography

| CSS role | Value | Disposition |
| --- | --- | --- |
| `--font-sans` | `-apple-system, BlinkMacSystemFont, "Inter Variable", "Segoe UI", system-ui, sans-serif` | adopt — resolves to the GPUI default system font (no explicit family needed) |
| `--font-mono` | `ui-monospace, "SF Mono", "SFMono-Regular", Menlo, Consolas, "Liberation Mono", monospace` | adopt (`metrics.rs::font_mono`, first platform-available entry) |
| `--text-2xs` … `--text-5xs` (+ line-height pairs) | 0.6875/0.625/0.5/0.4375rem | adopt (`metrics.rs::type_scale`) |
| `--font-size-prompt-touch` | `max(1rem, 16px)` | reject — touch-media-query concern; hoxay targets desktop macOS/Windows |

## Radius / spacing metrics

| CSS role | Value | Disposition |
| --- | --- | --- |
| `--radius` (+ `-sm/md/lg/xl/2xl/3xl` derived) | 0.5rem base | adopt (`metrics.rs::chrome_metrics`) |
| `--control-radius` | 0.5rem | adopt (`metrics.rs`) |
| sidebar/command/floating insets & gaps (`--sidebar-content-inset`, `--sidebar-control-gap`, `--sidebar-row-content-inset`, `--command-shell-inset`, `--command-content-inset`, `--floating-content-inset`) | 0.5–1rem | adopt (`metrics.rs`); surface wiring in #805/#806 |

## Motion / elevation

| CSS role | Value | Disposition |
| --- | --- | --- |
| `--motion-duration-fast` / `-base` | 120ms / 200ms | adopt (`metrics.rs::motion`) |
| `--motion-ease-standard` / `--ease-drawer` | cubic-bezier curves | adopt (`metrics.rs::Bezier`) |
| `--shadow-composer` / `-dark`, `--inset-shadow-control-highlight` / `-pressed` | shadow specs | adopt-N (surface tickets) |
| `--glass-blur` / `-opacity` / `-saturation` | 12–16px / 80% / ~1.1 | adopt-N (#807) |
| `--animate-*` (skeleton, notice-in, marker-*) | keyframes | reject as tokens — GPUI motion is code, not CSS; #807 ports the behavior |

## Layout / window metrics

| CSS role | Value | Disposition |
| --- | --- | --- |
| `--z-sheet` | 46 | adopt (`metrics.rs`) |
| `--workspace-topbar-height`, `--workspace-controls-*`, `--workspace-titlebar-*`, `--workspace-gutter*`, `--native-titlebar-height` | 40–52px, safe-area/env() geometry | partial adopt (`metrics.rs` titlebar/gutter metrics); safe-area/env() geometry maps to native window metrics in #805/#806 |
| `--stage-fade` fallback chain | sidebar-stage-fade → app-chrome-background | covered by `sidebar_stage_fade` |

## Corrections applied in `tokens.rs` (drift found by this audit)

1. light `background` `#fafafa` → `#fcfcfc` (zinc-25, not zinc-50)
2. light `muted_foreground` zinc-500 → zinc-800 `#27272a`
3. `primary`/`ring` hue: indigo `#4f46e5`/`#6366f6` → oklch-resolved
   `#1b4ed8`/`#346bf1`
4. light `code_background` `#f4f4f5` → `#ffffff`
5. light `sidebar_row_hover` `#f4f4f5` → `#fcfcfc` (zinc-25)
6. `terminal_selection_background` was opaque — CSS is 20%/25% alpha
7. dark `card`/`popover` 97%-alpha hsla → opaque `#111111`
8. dark sidebar block: `sidebar`/`sidebar_foreground`/row states/
   `control_surface`/`stage_fade`/`icon_color` re-aligned to the
   `[data-app-sidebar]` dark values (`#000`, `#f1f3f7`, fg-mix rows,
   `#0a0a0a`, `#8f8f8f` secondary label)
