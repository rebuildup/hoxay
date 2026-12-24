# Pen variable token audit (issue #1016, ADR-0043 / #1309)

> **Authority:** Pen `Variables` are the CPUI token canonical
> (`../cpui/pen-canonical.md` §3, ADR-0043). This audit extracts the
> accepted variable set and dispositions every variable against the
> current `crates/ui-cpui/src/theme/tokens.rs` (Electron/T3-derived)
> implementation. It is evidence for #1016, not a design proposal:
> values come only from the `.pen` file; roles come only from
> `pen-canonical.md` §3.

## 1. Extraction record

- Source: `docs/design/mockups/hoxay-shell.pen`
- Git blob: `2145a83733c93029e6a9d749f31ba17ea1f2e6b8`
- File sha256: `03c25f97dd31977c56affea87f90be281f714b398ecc125c89c56fd971f8ecbd`
- Extracted: 2026-12-12 via `GetVariables()` (pencil MCP `execute`,
  read-only; `.pen` sha256 verified unchanged after the call)
- Result: **92 variables**, theme axes `mode = [dark, light]`.
  Colors are `#RRGGBB` + optional alpha suffix; strings/numbers are
  scalar. `scm-*` entries are `$variable` aliases resolved at use.

## 2. Role mapping summary

`tokens.rs` `Tokens` fields were derived from `web/src/index.css`
(Electron). Pen re-bases the *values and roles*; where Pen is silent
the Electron semantic contract is retained (ADR-0043 §1). Dispositions:

- **match** — current resolved value equals the Pen value (both modes
  or the mode shown).
- **delta** — role maps but the resolved value differs; re-base
  required under #1016.
- **absent** — Pen defines the role but `Tokens` has no field yet.
- **electron-only** — `Tokens` field with no Pen counterpart; retained
  as semantic contract until Pen covers the role.
- **os-context** — Pen values that describe OS chrome the app never
  draws (ADR-0043 §2); excluded from in-app tokens.
- **frozen** — Pen defines the role for a frozen surface (settings,
  SCM contents, usage); token may be declared but no consumer lands
  until unfreeze.

### 2.1 Direct field mappings

| Pen variable | `Tokens` field | dark | light | Disposition |
| --- | --- | --- | --- | --- |
| `bg` | `background` | #000000 = | #FCFCFC = | match |
| `fg` | `foreground` | #F5F5F5 = | #18181B = | match |
| `card` | `card`, `popover` | #0D0D0D vs ≈#111 | #FFFFFF = | delta (dark) |
| `primary` | `primary` | #346BF1 = | #1B4ED8 = | match |
| `primary-fg` | `primary_foreground` | #FFFFFF = | #FFFFFF = | match |
| `secondary` | `secondary`, `muted` | alpha #FFFFFF08 vs opaque 3% mix | #FAFAFA vs #FAFAFB | delta (dark alpha form; light 1-off) |
| `secondary-fg` | `secondary_foreground` | #F5F5F5 = | #27272A = | match |
| `muted-fg` | `muted_foreground`, `sidebar_muted_foreground` | #A3A3A3 vs #A1A1A1 | #27272A = | delta (dark) |
| `accent` | `accent` | #FFFFFF0A vs opaque 4% mix | #F4F4F5 = | delta (dark alpha form) |
| `destructive` | `destructive` | #F14646 vs surface-tint mix | #EF4444 vs #FB2C36 | delta — **role check needed**: Pen `destructive` is a strong red, current field carries a dark surface tint; `destructive_surface` is the tint analog |
| `destructive-fg` | `destructive_foreground` | #FFFFFF vs #FF6467 | #FFFFFF vs #C10007 | delta |
| `error` | — (status role; `destructive` is the candidate owner) | #EF4444 | #EF4444 | absent — Pen keeps `error` and `destructive` distinct; current model conflates them |
| `info` | `info` | #3B82F6 vs #2B7FFF | #3B82F6 vs #2B7FFF | delta |
| `info-fg` | `info_foreground` | #60A5FA vs #51A2FF | #1D4ED8 vs #1447E6 | delta |
| `success` | `success` | #10B981 vs #00BC7D | #10B981 vs #00BC7D | delta |
| `success-fg` | `success_foreground` | #34D399 vs #00D492 | #047857 vs #007A55 | delta |
| `warning` | `warning` | #F59E0B vs #FE9A00 | #F59E0B vs #FE9A00 | delta |
| `warning-fg` | `warning_foreground` | #FBBF24 vs #FFB900 | #B45309 vs #BB4D00 | delta |
| `border` | `border`, `sidebar_border` | #FFFFFF14 ≈ 8% mix | #E4E4E7 = | near-match (dark: 7.8% vs 8%) |
| `input` | `input` | #FFFFFF1C ≈ 11% mix | #D4D4D8 = | near-match (dark) |
| `placeholder` | `placeholder` | #71717A vs #A1A1A1 | #71717A = | delta (dark) |
| `icon-muted` | `icon_muted` | #A3A3A3 vs #A1A1A1 | #71717A = | delta (dark) |
| `sidebar-bg` | `sidebar` | #000000 = | #FAFAFA = | match |
| `sidebar-fg` | `sidebar_foreground` | #F1F3F7 = | #18181B = | match |
| `sidebar-muted` | `sidebar_muted_foreground` | #A3A3A3 = | #27272A = | match |
| `control-bg` | `sidebar_control_surface` | #131313 vs #0A0A0A | #FFFFFF vs #F4F4F5 | delta — Pen `control-bg` is the field/control surface, not only the sidebar scope |
| `row-hover` | `sidebar_row_hover` (+ row-hover role) | #FFFFFF0A vs fg-8% mix | #FCFCFC = | delta (dark) |
| `row-selected` / `row-active` | `sidebar_row_selected` | #F1F3F712 (7%) / #F1F3F71C (11%) vs 11% mix | #FFFFFF = | match for `row-active`; `row-selected` (7%) has no dedicated field — see §3 |
| `secondary-label` | — | #A3A3A3 / #27272A | = `muted-fg` values | absent as dedicated field; alias of muted-fg |
| `glass` | `dropdown_glass` candidate | #0D0D0DE6 / #FFFFFFF2 | vs card@83.6% | delta — Pen `glass` is its own variable, not card-derived |
| `scrim`, `desktop`, `taskbar`, `sys-highlight`, `sys-menubar` | — | OS-context | OS-context | os-context (never rendered in-app) |

### 2.2 Pen-defined roles with no `Tokens` field yet (absent)

Group-level disposition; per-variable values in §4.

| Group | Variables | Notes |
| --- | --- | --- |
| Clear/alpha surface variants | `bg-clear`, `card-tint`, `sidebar-bg-clear`, `sidebar-muted-clear`, `row-hover-clear` | alpha-0 or tint forms used by floating chrome; need alpha-preserving token representation |
| Field/control surfaces | `field-bg`, `control-bg` (global), `footer-bg` | `control-bg` partially mapped above |
| Lines | `hairline`, `line-error`, `line-warning`, `line-info`, `line-success` | status-colored hairlines for inputs/badges |
| Pane chrome | `pane-border`, `pane-border-focused` | pane focus/blur frames (`rQn7x`, `u67fpV`) |
| Row/segment states | `row-active-ring`, `item-highlight`, `segment-track`, `segment-active` | segmented controls, highlighted items |
| Status tints | `tint-error`, `tint-info`, `tint-success`, `tint-warning` | badge/alert surface tints (10–16% alpha) |
| Elevation/focus | `raised-top/bottom/hi-top/hi-bottom/border/highlight/shadow`, `overlay-shadow`, `focus-ring`, `focus-halo` | overlay surfaces, dialogs, focus indication |
| Controls | `kbd-bg`, `scrollbar-thumb`, `thumb-on`, `thumb-off` | kbd chips, scrollbars |
| Agent identity | `agent-claude` (#D97757), `agent-codex` (#000/#FFF) | glyph colors; consumer is the agent identity component (`ui-kit` icon map), not `Tokens` |
| Geometry | `pane-grid-inset` = 8 (px) | canvas padding; contract in `../cpui/app-shell-layout.md` §4 |
| Fonts | `font-ui` = Inter, `font-mono` = JetBrains Mono | typeface canonical; resolution lives outside `Tokens` (#1016 font work) |

### 2.3 Electron-only `Tokens` fields (retained pending Pen coverage)

`popover`-family composites (`dropdown_glass`, `dropdown_glass_border`),
`destructive_surface`, `warning_surface`, `skeleton`, and the whole
`sidebar_global_*` block (settings-modal scope) have no Pen variable.
Per ADR-0043 §1 the Electron semantic contract persists where Pen is
silent; whether Pen intends `glass`/`card-tint`/`tint-*` to replace the
composites is a #1016 mapping decision, not a silent value swap.

### 2.4 Frozen-surface variables

`scm-*` (13 aliases → `$card`, `$border`, `$primary`, `$muted-fg`,
`$fg`, `$hairline`, `$icon-muted`, `$item-highlight`,
`$scrollbar-thumb`, `$accent`, `$success-fg`) feed the Source Control
right-panel surface — frozen under L2–L5/#1006. Declare tokens only;
no consumer work until unfreeze. `JoPwB` clean-state contradiction
remains #1315.

## 3. Alias & derived-value notes

- `scm-*` are `$variable` references, not literals — resolution
  inherits the target's dark/light theming automatically.
- `secondary-label`, `sidebar-secondary` carry muted-fg-family values;
  `sidebar-secondary` dark #8F8F8F matches the Electron sidebar-scope
  `--secondary-label` override recorded in `ui-kit-token-audit.md`.
- Pen expresses several Electron opaque mixes as alpha colors
  (`secondary`, `accent`, `border`, `input`, `row-*`, `tint-*`,
  `raised-*`). `tokens.rs` currently stores opaque composites for
  painting and re-emits alpha forms only in `tokens_json` for the
  #914 Token axis. The re-base must decide per role whether the
  canonical representation is alpha-over-surface or pre-composited —
  the Token axis comparison must use the same normalization on both
  legs.
- `mode` is the only theme axis (`[dark, light]`); there is no
  high-contrast/appearance variant in the variable set.

## 4. Full variable inventory

Values are verbatim from `GetVariables()` at the blob above;
`dark · light` order matches the `mode` axis.

| Variable | Value (dark · light) |
| --- | --- |
| `font-ui` | `Inter` (string) |
| `font-mono` | `JetBrains Mono` (string) |
| `bg` | dark `#000000` · light `#FCFCFC` |
| `bg-clear` | dark `#00000000` · light `#FCFCFC00` |
| `card` | dark `#0D0D0D` · light `#FFFFFF` |
| `card-tint` | dark `#0D0D0D66` · light `#FFFFFF66` |
| `sidebar-bg` | dark `#000000` · light `#FAFAFA` |
| `sidebar-bg-clear` | dark `#00000000` · light `#FAFAFA00` |
| `sidebar-fg` | dark `#F1F3F7` · light `#18181B` |
| `sidebar-muted` | dark `#A3A3A3` · light `#27272A` |
| `sidebar-muted-clear` | dark `#A3A3A300` · light `#27272A00` |
| `sidebar-secondary` | dark `#8F8F8F` · light `#27272A` |
| `footer-bg` | dark `#060606` · light `#FDFDFD` |
| `field-bg` | dark `#131313` · light `#FCFCFC` |
| `control-bg` | dark `#131313` · light `#FFFFFF` |
| `secondary` | dark `#FFFFFF08` · light `#FAFAFA` |
| `secondary-fg` | dark `#F5F5F5` · light `#27272A` |
| `secondary-label` | dark `#A3A3A3` · light `#27272A` |
| `glass` | dark `#0D0D0DE6` · light `#FFFFFFF2` |
| `scrim` | dark `#000000A6` · light `#00000080` |
| `desktop` | dark `#1A1A1E` · light `#D6D6DB` |
| `taskbar` | dark `#202024` · light `#F3F3F4` |
| `fg` | dark `#F5F5F5` · light `#18181B` |
| `muted-fg` | dark `#A3A3A3` · light `#27272A` |
| `icon-muted` | dark `#A3A3A3` · light `#71717A` |
| `placeholder` | dark `#71717A` · light `#71717A` |
| `primary-fg` | dark `#FFFFFF` · light `#FFFFFF` |
| `destructive-fg` | dark `#FFFFFF` · light `#FFFFFF` |
| `error-fg` | dark `#F87171` · light `#B91C1C` |
| `info-fg` | dark `#60A5FA` · light `#1D4ED8` |
| `success-fg` | dark `#34D399` · light `#047857` |
| `warning-fg` | dark `#FBBF24` · light `#B45309` |
| `border` | dark `#FFFFFF14` · light `#E4E4E7` |
| `hairline` | dark `#FFFFFF0D` · light `#E4E4E799` |
| `input` | dark `#FFFFFF1C` · light `#D4D4D8` |
| `line-error` | dark `#F1464652` · light `#EF444452` |
| `line-warning` | dark `#F59E0B52` · light `#F59E0B52` |
| `line-info` | dark `#3B82F652` · light `#3B82F652` |
| `line-success` | dark `#10B98152` · light `#10B98152` |
| `pane-border` | dark `#FFFFFF08` · light `#E4E4E766` |
| `pane-border-focused` | dark `#F5F5F54D` · light `#18181B26` |
| `row-hover` | dark `#FFFFFF0A` · light `#FCFCFC` |
| `row-hover-clear` | dark `#FFFFFF00` · light `#FCFCFC00` |
| `row-active` | dark `#F1F3F71C` · light `#FFFFFF` |
| `row-active-ring` | dark `#00000000` · light `#E4E4E7B3` |
| `row-selected` | dark `#F1F3F712` · light `#FFFFFF` |
| `item-highlight` | dark `#FFFFFF17` · light `#F4F4F5` |
| `accent` | dark `#FFFFFF0A` · light `#F4F4F5` |
| `segment-track` | dark `#0B0B0B` · light `#E9E9EA` |
| `segment-active` | dark `#FFFFFF14` · light `#FCFCFC` |
| `primary` | dark `#346BF1` · light `#1B4ED8` |
| `warning` | dark `#F59E0B` · light `#F59E0B` |
| `success` | dark `#10B981` · light `#10B981` |
| `error` | dark `#EF4444` · light `#EF4444` |
| `info` | dark `#3B82F6` · light `#3B82F6` |
| `destructive` | dark `#F14646` · light `#EF4444` |
| `tint-error` | dark `#F1464629` · light `#EF444414` |
| `tint-info` | dark `#3B82F629` · light `#3B82F614` |
| `tint-success` | dark `#10B98129` · light `#10B98114` |
| `tint-warning` | dark `#F59E0B29` · light `#F59E0B14` |
| `raised-top` | dark `#222224` · light `#FFFFFF` |
| `raised-bottom` | dark `#151517` · light `#F3F3F4` |
| `raised-hi-top` | dark `#343437` · light `#FFFFFF` |
| `raised-hi-bottom` | dark `#232325` · light `#ECECEE` |
| `raised-border` | dark `#FFFFFF24` · light `#0000001C` |
| `raised-highlight` | dark `#FFFFFF26` · light `#FFFFFF` |
| `raised-shadow` | dark `#000000B3` · light `#00000026` |
| `overlay-shadow` | dark `#00000066` · light `#00000026` |
| `focus-ring` | dark `#FFFFFF66` · light `#18181B66` |
| `focus-halo` | dark `#FFFFFF1F` · light `#18181B14` |
| `kbd-bg` | dark `#FFFFFF14` · light `#18181B12` |
| `scrollbar-thumb` | dark `#FFFFFF5C` · light `#00000040` |
| `thumb-on` | dark `#000000` · light `#FCFCFC` |
| `thumb-off` | dark `#A3A3A3` · light `#FCFCFC` |
| `agent-claude` | dark `#D97757` · light `#D97757` |
| `agent-codex` | dark `#FFFFFF` · light `#000000` |
| `pane-grid-inset` | `8` (number) |
| `sys-highlight` | dark `#0A84FF` · light `#007AFF` |
| `sys-menubar` | dark `#1F1F1FCC` · light `#F4F4F4CC` |
| `scm-action-bg` | `"$accent"` |
| `scm-added` | `"$success-fg"` |
| `scm-badge` | `"$primary"` |
| `scm-bg` | `"$card"` |
| `scm-border` | `"$border"` |
| `scm-button` | `"$primary"` |
| `scm-dim` | `"$muted-fg"` |
| `scm-fg` | `"$fg"` |
| `scm-file-icon` | `"$muted-fg"` |
| `scm-guide` | `"$hairline"` |
| `scm-icon` | `"$icon-muted"` |
| `scm-row` | `"$item-highlight"` |
| `scm-scroll` | `"$scrollbar-thumb"` |

(92 variables; `mode` theme axes: dark, light)

## 5. Owner & acceptance

- Owner: **#1016** (L1c tokens/fonts/glyphs); shell consumers land via
  #1015.
- Acceptance: the #1318 `token` axis evidence in
  `scripts/visual/verdict.ts` — per-region token dumps must match the
  Pen-resolved values above on the integration candidate; mismatches
  are `reject-mismatch`, not averages.
- Value re-basing landed under #1016: PR #1324 (existing-field values
  + `error`/`error_foreground` split), PR #1326 (absent-role fields),
  PR #1328 (font canonical), PR #1330 (agent glyph colors); scope
  approvals via #1325/#1327/#1329/#1331. Remaining dispositions:
  `sidebar_global_*` stays Electron-semantic (no Pen scoped variant),
  os-context variables are never rendered in-app, `scm-*` stays frozen.
