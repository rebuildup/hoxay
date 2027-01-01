# Pen visual canonical — node/variant → implementation → acceptance map

Issue #1309 / ADR-0043. This is the normative map between the Pen
design document and the CPUI product path: which Pen nodes are
canonical for what, which existing implementation/owner/layer
satisfies them, and which acceptance case proves them.

“Frozen” below describes the layer default. For a separately assigned
[#1789 operation](../../migration/layer-gates.md#individual-feature-tickets-1789),
apply the relevant Pen target now. Neither the frame nor a feature review
authorizes adjacent operations or establishes the layer.

## 1. Authority and precedence

| Source | Role under ADR-0043 |
| --- | --- |
| `docs/design/mockups/hoxay-shell.pen` (+ `docs/design/evidence/1303/` WebP/manifest) | **Visual, structural and information-placement canonical.** On any appearance conflict it wins over every other source. |
| Electron `src/`, `docs/design/ux/*`, `docs/migration/contracts/*` | Semantic, behavioral, operational and compatibility contract — what controls do, which states exist, keyboard/pointer/data identity. Where Pen is silent, this contract is rendered in Pen's visual grammar. |
| T3 Code @ `9cc4018c` | Reference for states Pen does not cover and for ported-primitive rationale. Not an appearance authority. |
| herdr / TUI | Daily-use semantic contract. Unchanged. |
| Existing CPUI/GPUI renderings | Regression/comparison evidence only. |

Rules:

- The `.pen` file, its components, variables and frames are **not
  edited for implementation convenience**. Formal changes go through
  the maintainer's design decision and a normal reviewed PR that also
  re-exports the affected frames (`docs/design/mockups/guide.md`).
- Demo content, fixed counts and fictional logs in Pen frames are
  **not** product state. Data identity comes from the existing
  contracts; `JoPwB`'s `100` count beside `No changes` is a recorded
  Pen-internal contradiction — real-data contract wins, and any
  required source fix is an explicit user design diff.
- Fixed coordinates are never copied; Pen frames demonstrate layout
  that must be reproduced by real layout logic that stretches.
- States Pen does not define (additional narrow/overflow/error/
  loading variants, OS behaviors, terminal semantics) are specified
  by extending the existing semantic contract into Pen's grammar —
  the specification is fixed *before* implementation, per #1309.

## 2. Canonical artifacts

| Artifact | Identity |
| --- | --- |
| Editable source | `docs/design/mockups/hoxay-shell.pen` — adopted via PR #1306 (head `02163b4a`, merge `be4f4fb5`); adoption-evidence Pen blob `2145a83733c93029e6a9d749f31ba17ea1f2e6b8`. Git HEAD is canonical; the SHA is provenance. |
| Review exports | `docs/design/evidence/1303/manifest.json` + 18 lossless WebP at 1×. Derived references, not runtime evidence. |
| Pages | `Pages` (17 product frames), `Components` (masters), `Panels` (`Panel Library`), `Clean Source Control Verification` (`JoPwB`). |
| Theme | single `mode` variable: `dark`, `light`. |

## 3. Theme / primitive tokens

Pen `Variables` are the token canonical. CPUI resolves them through
`crates/ui-cpui/src/theme/tokens.rs` (re-exported as `ui_cpui::tokens`;
the value re-base landed via #1322/#1324/#1326/#1330). The full
variable inventory and per-field dispositions live in
`../conformance/pen-token-audit.md`; the Electron token names remain
the implementation vocabulary where a role corresponds. Extraction
rule: values are read from the `.pen` file at the accepted commit;
this table fixes roles, not literals.

| Pen variable group | Members | Role | CPUI owner | Acceptance |
| --- | --- | --- | --- | --- |
| Fonts | `font-ui` = Inter, `font-mono` = JetBrains Mono | UI/mono typeface canonical | `tokens.rs` registers bundled Inter 4.1 and JetBrains Mono 2.304 for window paint and terminal measurement | bundled-font load and advance test, plus frame text metrics in capture evaluation |
| Surfaces | `bg`, `card`, `sidebar-bg`, `field-bg`, `control-bg`, `footer-bg`, `secondary`, `glass`, `scrim`, `desktop`, `taskbar` | surface stack per region | `tokens.rs`, chrome/panel backgrounds | per-frame surface eval |
| Text | `fg`, `muted-fg`, `secondary-label`, `secondary-fg`, `icon-muted`, `placeholder`, `primary-fg`, `destructive-fg`, `error-fg`, `info-fg`, `success-fg`, `warning-fg` | text/icon color roles | `tokens.rs` | token axis |
| Lines | `border`, `hairline`, `input`, `line-error`, `line-warning`, `line-info`, `line-success`, `pane-border`, `pane-border-focused` | borders incl. focused-pane emphasis | `tokens.rs`, pane frame chrome | pane focus/blur frames (`rQn7x`, `u67fpV`) |
| Row states | `row-hover`, `row-active`, `row-active-ring`, `row-selected`, `row-hover-clear`, `item-highlight`, `accent`, `segment-track`, `segment-active` | list/segmented control states | `tokens.rs`, row components | row state captures |
| Status tints | `primary`, `warning`, `success`, `error`, `info`, `destructive`, `tint-*` | badge/alert/icon colors | `tokens.rs`, status badge | badge glyph eval |
| Elevation | `raised-top`, `raised-bottom`, `raised-hi-top`, `raised-hi-bottom`, `raised-border`, `raised-highlight`, `raised-shadow`, `overlay-shadow`, `focus-ring`, `focus-halo`, `kbd-bg`, `scrollbar-thumb`, `thumb-on`, `thumb-off` | overlays, kbd, scrollbars, focus | `tokens.rs`, overlay surfaces | overlay frames (§6) |
| Agent identity | `agent-claude`, `agent-codex` + `AgentGlyph`/`Agent Status Badge` variants (`xTBxW`, `DW6aa` on `vqcBB`; base masters `JB4vd`) | agent glyph color/shape canonical | agent identity components (`chrome/`, `ui-kit` icon map) | glyph eval vs `FO9PY`/shelf rows |
| Source Control | `scm-bg/fg/icon/dim/border/guide/row/action-bg/button/badge/added/scroll/file-icon` | right-panel Source Control surface tokens | surface tokens when SCM surface lands (frozen scope) | `JoPwB`, `zGpFe`, `Y4kEX5` panels |
| Geometry | `pane-grid-inset` = 8 | shared pane/header inset (px) | canvas padding in `app-shell-layout.md` §4 | pane grid geometry eval |

## 4. Component primitives — `Components` page, `Component Library` (`yIPOr`)

Each band lists spec components; names below are the Pen node names.
CPUI owners are the `crates/ui-cpui` modules porting the corresponding
primitive; acceptance is the story/conformance case plus the Pen frame
that exercises the variant.

| Pen band | Spec components (node names) | CPUI owner area | Layer | Acceptance case |
| --- | --- | --- | --- | --- |
| Actions | `Button`, `Icon Button`, `Switch`, `Segmented Item`, `Kbd`, `Panel Control` | `ui-cpui` control primitives | L1b foundation | component stories + state frames |
| Fields | `Input`, `Select Trigger`, `Textarea`, `Search Field` | field primitives | L1b foundation | field states (rest/hover/focus/disabled) |
| Status & identity | `Status Badge`, `Status Text`, `Agent Icon` | status/agent components | L1b | agent row/shelf frames |
| Navigation | `Tab`, `Panel Tab`, `Tab Icon`, `Settings Nav Item`, `Breadcrumb`, `Command Item` | tab strip, panel tab bar, settings nav, breadcrumb, palette items | L1b | header/tab frames (`ObqcY` tree), `TPVUE`, `nuoTs` |
| Rows | `Workspace Row`, `Machine Folder Header`, `Agent Row`, `Shelf Header`, `File Row`, `Worktree Row`, `Details Field` | sidebar rows, shelves, file/worktree rows, details | L1b (+frozen surfaces for file/worktree) | sidebar frames (`k8KEr` tree) |
| Surfaces | `Pane`, `Settings Row`, `Theme Tile`, `Dialog Header`, `Dialog Footer` | pane chrome, settings rows, theme picker, dialogs | L1b foundation; settings surface frozen | pane frames (`LnHSA` tree), dialog panels |
| Feedback | `Alert`, `Toast`, `Tooltip`, `Surface Empty` | alert/toast/tooltip/empty primitives | L1b foundation | overlay/panel frames |
| Window chrome & system menus | `Traffic Lights`, `Caption Buttons`, `System Menu Item`, `System Menu`, `System Menu Bar`, `Windows Menu Bar (Alt)` | OS chrome reference only — **never rendered inside the app** (see §5) | L1a | window-mode frames are OS-context references, not in-app targets |
| Composites | `Sidebar Header`, `Sidebar Search Row`, `Sidebar Footer`, `Panel Tab Bar`, `Workspace Header`, `Pane Grid`, `Command Palette`, `Settings Content Header`, `Windows Taskbar`, `Empty · compact`, `Settings Section Header`, `Thread Details` | shell composites in `crates/ui-cpui/src/chrome/` | L1b | shell frames (§5) |

Other masters on `Components`: `AgentGlyph · Base masters` (`JB4vd`),
`Agent identity · masters` (`vqcBB`: `AgentGlyph` variants `xTBxW`,
`Agent Status Badge` variants `DW6aa`), `Shell · Hover & Context
Overlays` (`Mu8wz`: `Context Menu Item` variants `NVin4` with rest/
highlighted/disabled/destructive children `TeGfa`/`DjB75`/`j0rqH`/
`o22bB`; context menu masters `HC7QF` machine, `Sno6l` workspace,
`mN2PG` tab, `ijNkL` pane; `sokjy` Agent Hover Card).

## 5. Shell regions — `Pages` frames

Canonical node IDs below are the instance paths inside each page
frame; the same component masters appear on `Components`. Measured
geometry for every region (extracted from the `.pen` at blob
`2145a837`) is recorded in `../conformance/pen-geometry-audit.md`.

| Region | Canonical nodes (page `rQn7x` unless noted) | CPUI owner | Layer | Acceptance |
| --- | --- | --- | --- | --- |
| System menu bar | `x21h5` (OS chrome — reference only) | n/a (OS-owned) | — | excluded from in-app render |
| Window frame | `mHqsz` `Window`; caption buttons `ObqcY/cT34z` (`cnEwd`/`Z1Y0I`/`dUrFH`) | `product_app.rs` window + header chrome | L1a | `B1BIYI`/`IvaOi`/`Po1RF`/`rN8DH` + OS matrix panels |
| Sidebar | `k8KEr` `Sidebar` → `kid2G` header capsule/traffic lights/wordmark/trigger/history (`O5yrr`,`i6AUvC`,`Y8M4v`,`c1dUw`), `r2nrh` body → `tm7l7` search row, `s8B29R` workspace list (rows `sciDW`,`KmUXJ`,`R80Ch`,`r5te6j`), `iDdds` dock float → `ZbYJS` Agents Dock, `x1VmV` footer (`v9Ml7x` Settings, `akicH` Usage) | `chrome/sidebar.rs`, `shell.rs` | L1b | `rQn7x`,`u67fpV`,`aP21x`,`kFTd7` |
| Workspace header | `ObqcY` → `aNN60` Header Left → `TdUiN` Breadcrumb (`CMzVu`/`Sn2n2`/`CrGzl`), `oYxBP` Tab Switch → `bhOGx` Tabs Viewport + `iNmHW` New Tab; `CL31v` Panel Controls (`Bbams` Thread Details, `T3Cgz` Right Panel) | `chrome/` header + tab strip | L1b | all shell frames |
| Canvas / pane grid | `g9PFIi` `Canvas` → `LnHSA` `Pane Grid` → `aszdI` Pane·1 (`gZ4Yj` title bar: `BKdEx` icon, `EsLjc` title, `XzzUx` controls; `g9a7eS` body: `DJIio` terminal), `Q245r` Right Column → `BlcOG` Pane·2, `DmH9Q` Pane·3 | `chrome/` canvas + pane frames, `terminal/` host | L1b/L1d | `rQn7x`,`oEOh5`,`u67fpV` (zoomed) |
| Right panel (docked) | `oEOh5` frame → `N69q2W` `Right Panel` → `goOMN` `Panel Tab Bar` (`rLL5N` Tab Switch, `agxpi` Tabs Scroll, `NtSzr` Tabs Fade, `VWYL6` Caption Cluster), `Cu42k` `Surface Float` → `cMhrY` `Surface Host` | right-panel chrome + surface host | L1b chrome; surface contents per layer | `oEOh5`, `aP21x`, panel library panels |
| Attention/shelf | Agents Dock `ZbYJS` + `Shelf Header`/`Agent Row` specs | sidebar shelves | L1b | `rQn7x`,`FO9PY` |

Panel/tab visual grammar is unified: terminal tabs and right-panel tabs
share the same tab grammar per #1309's fixed targets.

### Shelf header state (#1403)

The `fs2Wu` master resolves by tone and expansion. The live renderer is
`chrome/sidebar.rs` (`dock_shelves` supplies data and `shelf` renders the header).
The specimen width is 240 px. The header fills the dock's available width,
with height 32 px, radius 6 px, left/right padding 10/8 px, outer gap 6 px,
and label-group gap 4 px.

| Variant | Dock instance examples | Label / 12 px chevron | Right-hand summary |
| --- | --- | --- | --- |
| `B7wz7` muted, expanded | `EKvWe`, `aWUfq`, `vgF5g`, `eLFFC` | 12 px / 500 `sidebar-muted`; down | Icons `hvqwn` and count `QMIAs` disabled. Descendant kind or count overrides leave the parent disabled. |
| `UI81O` muted, collapsed | `e8dDqm`, `aROWX`, `lqaDN`, `n1Q3Sq`, `Z5bWCc`, `s6LXYW`, `n5elvD`, `rKaxy`, `Ju6Kg`, `E9y2cG` | Same label; right | `lpZMZ` resolves up to three 16 px `ae895` marks, with instance overrides selecting kinds and disabling unused slots. `ZGCM3` is an 11 px / 1.25 line-height count. |
| `Vhfyh` attention, expanded | `tbuI7`, `WBFFh` | 12 px / 600 `sidebar-fg`; down in `sidebar-muted` | Icons `zaMoH` and count `VBHey` disabled. |
| `ZCIgI` attention, collapsed | `eZtT0` | Same label; right in `sidebar-muted` | Icons `H5GbCR` honor slot overrides and `ts836` is an 11 px / 1.25 line-height count. |

Names, kinds and counts come from the live agent projection. The count covers
the entire shelf, including entries outside visible rows. The header retains
its accessible count and exposes the current expanded state. The shell operation test
`shelf_disclosure_draws_summary_only_when_collapsed` samples the rendered
summary after pointer-driven expansion and collapse in both themes. Pen
comparison also requires native crops for the four variants, including the
chevron, label weight, agent marks and count.

The header also participates in keyboard navigation: Tab reaches the
disclosure, Enter and Space toggle it, and focus remains on the header after
each transition. `shelf_header_is_keyboard_operable` exercises these actions
on the product shell with an isolated snapshot.

While the sidebar query contains non-whitespace text, the workspace results occupy the body
and the Agents Dock is hidden, matching the sidebar search state (`T3Fwca` / `Wf65n`) and
`WorkspaceSidebar.tsx`. Clearing the query restores the dock and its prior
disclosure state. `searching_hides_agents_dock_and_restores_it_on_clear`
exercises the rendered body in both themes.

## 6. Window chrome — `Pages` window-mode frames + OS panels

| Frame | State | Canonical nodes | Owner/layer | Acceptance |
| --- | --- | --- | --- | --- |
| `B1BIYI` | Windows 11 windowed + right panel docked | frame tree + caption cluster masters | L1a (#1014, ADR-0042, #1045/#1046) | real-window capture Win11 |
| `IvaOi` | Windows 11 maximized | same | L1a | same |
| `Po1RF` | Windows 11 fullscreen | same | L1a | same |
| `rN8DH` | macOS fullscreen, header hover-reveal | same + hover reveal behavior | L1a | macOS fullscreen capture |
| Panel Library OS panels | `Menu Compositions` (`pWwC0`), `Alt States` (`blyak`), `Caption States` (`qMTbV`), `OS State Matrix` (`u38tV1`) | reference for native menu/caption behavior | L1a + OS integration | interactive OS checks (layer-gates L1a rows) |

OS menu bar, desktop and taskbar pixels in Pen are **context
references** — the app never draws them (ADR-0043 §2; #1309 fixed
target). Demo window titles/traffic-light colors are not product
values: on macOS the standard close/minimize/zoom controls are
rendered and painted by AppKit inside the `HiddenInset` capsule, so
their fill/hue is OS-owned. Pen-verdict acceptance for that hue binds
the platform-native state — the product control must equal the same
OS build's standard AppKit control under identical appearance and
active state, proven by `osControl` evidence and independent review
(#1494); it is not a license to draw substitute buttons or to mask
the capsule.

## 7. Overlays — `Pages` overlay frames + `Mu8wz` masters

| Frame | State | Masters/panels | Owner | Acceptance |
| --- | --- | --- | --- | --- |
| `TPVUE` | Settings routed overlay | `Settings Nav` variants `Q9ebUq`/`VO9T1`/`xNKjd`; `Settings · General/Appearance/Connections/Terminal/Diagnostics/About` panels | settings surface (frozen until unfrozen) | settings frames when unfrozen; nav grammar now |
| `nuoTs` | Command menu (⌘K) | `Command Palette` composite (`Y9sYb4` spec, `a6rW7` ref), `Command Item` spec | palette overlay | `nuoTs` frame + palette scenario |
| `nhwoS` | Workspace row context menu | `Sno6l` + `NVin4` item variants | workspace row menu | overlay frame + menu scenario |
| `hNwFL` | Device row context menu (light) | `HC7QF` + item variants | machine row menu | overlay frame |
| `d8olD` | Terminal tab context menu | `mN2PG` + item variants (disabled/first-tab states) | tab context menu | overlay frame |
| `CyyNH` | Terminal pane context menu | `ijNkL` + item variants | pane context menu | overlay frame |
| `FO9PY` | Agent row hover details, instance `Z8SCA` | `sokjy`: 238 px glass, radius 8, inner `border`, blur 16, shadow y8/blur24, 12 px content inset and 8 px gaps. `j9I1XZ`/`h7bhmx`/`z78wOa` use 12 px type in 15 px rows, with 12 px icons. | `chrome/sidebar.rs::agent_hover_card` counts the inner stroke toward the inset and anchors at the sidebar edge, or above/below the triggering row when space is tight. `components/nav/shell_rows.rs` uses the same row metrics for herdr's working directory and pane ID when supplied. | pointer overlap, keyboard/Escape and 1×/2× product geometry; native overlay proof pending |
| Agent row context menu | Product actions use shared Pen menu item states `NVin4`. The agent row has its own details actions and uses the shared shell menu interaction path. | `chrome/sidebar.rs::agent_context_menu` opens from pointer or context-menu key, retains its row as the focus return target, and dispatches the original agent actions. The shell grants the menu ownership of the opening key and the dismissing press. | pointer release, Escape, outside press and focus restoration through CPUI; native operation pending |
| `NVin4` · rest `TeGfa`, highlighted `DjB75`, disabled `j0rqH`, destructive `o22bB` | Each row is 28 px high with 16 px icons and 14 px labels. Highlight uses `accent` over the glass and preserves the muted icon and normal label colors. Disabled opacity is 0.64. Destructive icons and labels use `error-fg`. | `components/overlays/menu.rs` supplies the shared styles to the product menus. The popup counts its inner stroke toward the 4 px inset, and separator lines use `border` inside 4 px vertical padding. | first-tab disabled items, keyboard highlight, destructive close and separator in 1×/2× captures |
| `hg349` | Device add hover tooltip | Instance `L6HLa` uses `caKhI`: radius 6, 1 px `border`, `glass`, 8 × 4 px text inset and 12 px Inter regular in `fg`. Override `od8zU/Z8diwo/kn0Kx` uses a 16 px plus in `sidebar-fg`. | `chrome/sidebar.rs::folder_header` centers the tooltip below the add control. CPUI keeps the tooltip inside the viewport and delivers the press and release to the device button. | local hover, focus, dismissal and workspace action regression; presented overlay frame required |

Behavior contract (secondary-click vs context-menu key, hover vs
focus, anchor/disabled/destructive/keyboard/dismiss/z-order) stays
with the existing Electron-derived interaction spec
(`docs/design/ux/interaction.md`, `docs/migration/contracts/ui-shell.md`);
Pen fixes the *visual* result. #1217's pointer-press anchor and
viewport-bounded scroll work is `reuse` — semantics unchanged, visuals
re-based to `NVin4`/menu masters.

The live device, workspace, tab and pane menus share the Pen glass panel
style, including the rounded 16 px backdrop blur. An offscreen regression
test compares partial and full redraws at 1× and 2× and checks that the
rounded corners and closing frame preserve the backdrop.

### Shell material contracts (#1403)

| Pen masters | Resolved material | Live owner and remaining proof |
| --- | --- | --- |
| `l82vJ1` (`ofJuy`, `Drf8K`, `k9sWa`), New Workspace `ERoxx`, Settings `v9Ml7x`, history `Y8M4v`/`c1dUw` | `raised-top` to `raised-bottom`; inner 1 px `raised-border`; outer `raised-shadow` at y=1/blur=2 and y=6/blur=16; inner `raised-highlight` at y=1. | `chrome/sidebar.rs` shares `Raised::Surface`. |
| Search Field `aiycQ` · empty `JO3j9`, filled `qUAb3`, focus `R2JUw9` | All three use the raised material at radius 16 and height 32. The focus variant replaces the inner stroke with `focus-ring` and adds a centered `focus-halo` with 6 px blur. The nested fields `zwErQ`/`gM9lh`/`m5o0fo` select these states for Sidebar Search Row `pUQkZ`. Light instances use the same variants with theme variables. | `chrome/sidebar.rs::search_block` shares `Raised::Surface` and applies the focus stroke and halo only while the input owns focus. Panels `g9rctj` and `pQi4d` show the empty row (`tm7l7` and `E9pob`); `Wf65n` shows the filled row `aKGqO`. The focus state is specified by `Hd8x8` and its light instance `H4kMo`. |
| Slash Key `impmy` and label `S115ds` | Empty variant, 18 × 18 px, radius 5, `kbd-bg`, inner `raised-border` (1 px top and sides, 2 px bottom), 11 px regular `font-ui` in `sidebar-muted`. | `chrome/sidebar.rs::search_keycap` draws the state using the effective binding hint. `sidebar.search` focuses a visible sidebar from shell focus. Text editors, terminal focus, menus, overlays and IME composition keep ownership of their input. The focus and filled variants omit the hint. |
| Search Query `HFnbo`/`ugny5`/`M37Q7` and Clear `p0vVit`/`n5B4b` | Query is 13 px medium `font-ui`; empty uses `sidebar-muted`, filled uses `sidebar-fg`. The clear affordance has a 20 × 20 px target with a centered 12 px close glyph. | `chrome/sidebar.rs::search_block` supplies the font and colors to CPUI's text editor. The built-in clear control retains the query's focus while clearing it, and Escape has the same effect. |
| Search row New Workspace `ERoxx`/`ttoMA`/`CWut1` | The three instances use a 6 px gap from the search field and override the small icon button with raised material and a 16 px `square-pen` glyph in `sidebar-fg`. | `chrome/sidebar.rs::search_block` renders the same composition in all three search states. |
| Header Capsule `O5yrr`/`wzdVY` (macOS) and `C7rVU`/`xTyQs` (Windows) | Shared raised finish at 32×r16 with the macOS traffic-light slot, or 28×r14 for Windows. The trigger (`i6AUvC`/`W1bjq`) uses the instance override `panel-left`. History controls use 16 px glyphs for `sm` and 14 px for `xs`. Disabled masters `v4juA` and `T1A7y4` use capsule opacity 0.64 and glyph opacity 0.4. Each control has its own raised finish and a 6 px gap. | `chrome/sidebar.rs::header_capsule` uses `Raised::Surface` on the product path. macOS reserves the native traffic-light slot. The expanded trigger is in the header and `chrome/shell.rs` renders the reopen trigger when collapsed. The same capsule and action material render on fullscreen hover. The macOS adapter places the native traffic lights inside the exposed capsule. |
| Sidebar Header `ESIWs` · macOS `ejsqF` / `Q5WZp6` / `tEm92`, Windows `D71fV` / `kgoP6` / `VnYV0` | The fullscreen hidden variants have height zero. Hover reveals the same controls in place at 52 px on macOS and 40 px on Windows. `rN8DH` instantiates the hover override through `t9Can`; `Po1RF` instantiates the hidden override through `AW437`. Their workspace header keeps its own 52 px or 40 px height. | `chrome/shell.rs` observes the top sidebar region and keeps the Windows header visible over the top row after reveal so the caption remains reachable. `chrome/sidebar.rs` mounts or removes the header from the flow and allocates the sidebar body with its actual height. |
| Windows caption cluster `wcOq9` · windowed `u0OVhP`, maximized `shO9k` | Three adjacent 46 × 32 px targets. Minimize and Close use 10 px glyphs; Maximize uses a 10 px outline; Restore uses the 12 px overlapping-window path `uFfYH`. | `chrome/shell.rs::caption_buttons` paints these paths at the trailing edge of the workspace or its docked panel. The restored fullscreen transition sends an exit-fullscreen request, and the maximized transition uses the existing window toggle. Presented hardware proof remains pending. |
| Stale Canvas `f7u4Yw` → `cUYa3` in `kFTd7`, compact empty instance `YyJwE` | The instance fills the available canvas. It inherits the background, radius 12, 1 px inner stroke, near shadow (y1 / blur 2), far shadow (y10 / blur 28) and inner highlight. The compact content has a 384 px maximum width, 17 px title and 13 px description. `JGeH2` selects an outline `sm` action and overrides the icon with `refresh-cw`. | `chrome/shell.rs::stale_canvas` renders the held or down connection state with current machine data and calls the supported reconnect handler. The machine label remains in the workspace header. The test fixture uses live menu state to reach this view without reusing the design's SSH error text. |
| Active workspace row `uGgRo`/`q4pUGd` and agent row `a9anlI` | Same gradient, stroke and inset highlight, with outer shadows y=1/blur=1 and y=3/blur=8. | `chrome/sidebar.rs` uses `Raised::ListRow` on the active variants. |
| Active tabs `WAF3x`/`PX3Sc`, panel controls `LpGF9`/`Sp3dO` and panel tabs `roFFx`/`rIVoG` | Same gradient, stroke and inset highlight, with outer shadows y=1/blur=1 and y=2/blur=4. | `chrome/shell.rs` uses `Raised::Tab` for active terminal tabs, panel controls and panel tabs. The panel tabs use the 26 px height and 13 px radius from the master. |
| `HC7QF`, `Sno6l`, `mN2PG`, `ijNkL`, `sokjy` | `glass` (#0D0D0DE6 dark, #FFFFFFF2 light), inner 1 px `border`, radius 8, background blur 16, outer `overlay-shadow` at y=8/blur=24. | `floating_glass_style` in `components/overlays/menu.rs`. The menus and live hover card share the material. Stable hover and native interaction proof remain in #1404. |
| `PDomE`, `iY5Ru`, `LrR8O` | `glass` and a centered 1 px `border` in all three. Default has radius 16, background blur 16 and outer `overlay-shadow` at y=24/blur=40. Query and empty have radius 12 and outer `overlay-shadow` at y=12/blur=32. | `theme/palette.rs` uses CPUI's centered stroke, with the editor, result list and footer clipped inside the decorated card. The outer half of the stroke and the shadow extend past the card. Native visual checks still cover all three states. |
| `riT87` | Default footer fills with `accent` and uses a centered 1 px `hairline` on its top edge. | `theme/palette.rs::palette_footer` paints the divider across the list–footer boundary and keeps the fill behind the outer glass stroke. Product captures and pixel tests cover 1×/2× in both themes. |
| `ZUbBo` / `akjEC` | Add Surface uses 180 px glass, a centered 1 px `border`, radius 8, outer `overlay-shadow` at y=12/blur=32, and 4 px inset. Rows are 28 px with 8 px horizontal padding, 8 px gap, 16 px muted icons and 13 px labels. Separator `vgmVZ` uses 4 px vertical padding and a 1 px `border` before Settings `Wlkf5`. | `chrome/shell.rs` uses the shared centered glass and anchored CPUI menu. The eight authored surface actions appear in Pen order, followed by the additional supported surfaces and Settings. Keyboard navigation skips unavailable pane actions and reveals the selection in a short window. Direct Pen raster and native comparison are pending. |
| `kSzKl`, `r3zOvf`, `CTGL7` | `glass`, inner 1 px `border`, radius 16, background blur 12, outer `raised-shadow` at y=12/blur=32. | Thread Details density variants remain under their surface freeze. |

The palette frame in `nuoTs/NnxDT` sits 90 px below the window top. Its
master `PDomE` and the query master `iY5Ru` used by `a6rW7` measure
576 × 500 px. The no-results frame `LrR8O` measures 576 × 420 px.
`theme/palette.rs` follows the frame sizes and fits the card to small
viewports. The input rows `y3M4ej`, `gbzNE` and `D73NQV` share the
46 px height, 16 px search icon and 13 px text. The Pen caret uses
`fg` and follows the position in CPUI's text editor. The modal gives
that editor focus, routes arrows to command selection, and restores
the opening widget's focus on Escape or dismissal. Command Item `L7zyv`
uses 28 px rows with a 4 px radius and `item-highlight` on the selected
row. Palette content keeps the Pen horizontal insets from the outer
glass edge. The result list accounts for the renderer's border inset
before placing row glyphs, labels, and trailing controls. The live list
uses the available actions and workspaces. Arrow keys reveal the
highlight across the scroll boundary, including wraparound. Editing the
query or reopening the palette resets selection and scroll to the first
result. The Go To list uses the same reveal calculation with its own row
height. The footer tint lands inside the rounded glass and beneath
the lower stroke. Footer
`riT87` uses filled keycaps, while `J9IiH` and `mjo5l` use the
`Q0n6Z` outline variant with its 2 px bottom stroke. The empty footer
`mjo5l` keeps only Esc. The product regression exercises these states
with the palette shortcut, keyboard filtering, Enter and Escape.

`Y6qBWB` creates a workspace on the current machine through the same
bridge call as the sidebar. `kSVjg` uses the shell's persisted sidebar
toggle and the effective shortcut. `vjyU2` opens Settings.
`r3PMGV` and `Nx9Hw` open the existing Source Control and Agent
details surfaces when the live canvas has a focused pane. The
`g34fbb` workspace group uses live snapshots across the machine
registry. `A2SE1` and `BYr2z` use the shared workspace title and
append the machine label when several devices are present. The
`mDMq2` Machines group follows Workspaces with the 8 px list gap.
`vgoBu/VFBSV` use the regular 12 px group label. `sDPmb` uses the
default 28 px Command Item variant with the monitor override and
no trailing content. Choosing a machine uses the existing bridge
session, connects on demand, and reads a fresh full snapshot before
focusing its current or first workspace. Disabled, unavailable, and
empty machines lead to Connections.

`FJhFt` is the fourth action. `US6Yr` uses the 16 px square terminal
glyph, and `jm6Oy` uses the 14 px chevron at 60% opacity. The drill-in
keeps the modal editor active and uses the existing Go To row model and
row body. The product groups live workspace, tab, and pane rows by
machine and workspace. Status queries retain the matching pane's parent
rows from the same machine. A jump checks a fresh session snapshot,
waits for workspace focus before requesting tab or pane focus, and
updates the route when the requested focus succeeds.

The Pen verdict CLI requires unmasked, independently reviewed local
`material` and `component-state` comparisons for the affected reference
frames. In `rQn7x` capsule `O5yrr` within header instance `kid2G` and dock
instance `ZbYJS` have material proof, while `WBFFh`, `n1Q3Sq`, `Z5bWCc`, `s6LXYW` and `n5elvD`
each have shelf-state proof. The command palette, thread details and
menu/tooltip/hover-card references require both axes on their canonical
overlay node, including the visible instances `Y8VsG` and `L6HLa`. A missing region or axis invalidates an otherwise passing
capture. The local comparison records the actual finish and variant,
including hidden descendants and visible marks and counts. Geometry
and a matching shell observation still serve their own axes.

## 8. Panels & states — `Panels` page, `Panel Library` (`T7isPL`)

| Band | Panel rows (node names) | Surface/owner | Layer | Acceptance |
| --- | --- | --- | --- | --- |
| Sidebar | `Workspace Sidebar · Card` (`g9rctj`), `· Multi-machine` (`pQi4d`), `· Search` (`Wf65n`), `Agents Dock` variants `l82vJ1` | sidebar composites | L1b | shell frames |
| Right panel | `Source Control` (`zGpFe`), `· Clean` (`Y4kEX5`), `Agent details` (`HTwOL`), `Worktrees` (`wRF4T`), `Add surface` (`ZUbBo`) | right-panel surfaces | chrome L1b; contents frozen (L2–L5/#1006) | panel frames when unfrozen |
| Settings | `Settings Nav` ×3 + `Settings · General/Appearance/Connections/Terminal/Diagnostics/About` | settings surface | frozen | `TPVUE` + panels |
| Usage & limits | `Usage Modal · Limits` (`tEKTU`), `· Usage & cost` (`I4Yayl`) | usage modal | frozen | panels |
| Overlays | `Pane Context Card` (`R4K01`), `Command Palette` (`a6rW7`), `Toast Viewport` expanded/collapsed (`aiOPH`/`hu2Do`) | overlay composites | L1b foundation | overlay frames |
| Dialogs | `Add machine` (+`Error`), `Rename machine`, `Remove machine`, `Prompt agent`, `Send text`, `Close workspace` | dialog surfaces | per-capability | dialog panels |
| Machine row menu | `Machine Row · Menu open` (`h9AjQ`) | context menu | L1b | `hNwFL` |
| Thread details | `Thread Details` ref `H54bZ` + items menu `dxn3s` | details surface | L1b/frozen content | `aP21x` |
| Canvas states | `Connecting` (`E4vnOh`), `Loading` (`NE7Mo`), `Stale` (`f7u4Yw`), `Disabled` (`wzc71`), `Error` (`U9Fopu`), `No workspaces` (`bDP6H`), `No panes` (`o6MfXy`) | canvas session states | L1b | canvas-state captures (verification.md row) |
| Desktop chrome | menu bar/menu/caption/OS-matrix panels (§6) | OS context | L1a | OS checks |

`JoPwB` (page `Clean Source Control Verification`): Source Control
clean state — `Panel Tab Bar` `l4ophd`, `Surface Host · Clean`
`dCxRX`, message/commit rows (`l01az`,`Ti67h`), `Changes Tree · Clean`
`q3om1p`. Known contradiction: `100` count + prominent Commit beside
`No changes` — see §1 rules; the clean-state data contract
(`docs/migration/contracts/*`, ui-shell) wins until the maintainer
issues a design diff.

## 9. Coverage classification of existing work (#1309 condition 3)

| Class | Items |
| --- | --- |
| `reuse` (semantic/behavioral, unchanged) | bridge invariants, herdr RPC semantics, terminal I/O/IME/selection/paste, context-menu action sets & ordering semantics, dialog flows, canvas session-state machine, window metrics/lifecycle contract (L1a mechanics), ui-conformance scenario vocabulary, scope-gate mechanism |
| `visual-change` (re-based to Pen) | all shell chrome appearance (sidebar rows/header/footer, header breadcrumb/tab strip, pane title bars & borders, panel tab bar, canvas insets/radii), theme tokens (Pen variables replace Electron-derived values for CPUI), fonts (Inter / JetBrains Mono), overlay visuals (menus, hover card, tooltip, palette, dialogs), agent glyph/status presentation, window-mode visuals |
| `semantic-change` | none authorized by static images; any Pen-implied behavior delta (e.g. dock/collapse/zoom affordances) is specified from the existing interaction contract first, then visually matched |
| `not-covered` (Pen silent → existing contract in Pen grammar) | narrow/overflow variants beyond drawn frames, additional error/empty/loading states, OS menu/caption behaviors, terminal cell rendering, drag/swap DnD, animation/motion details |
| `unresolved` | `JoPwB` count/action contradiction (needs maintainer design diff if Pen is corrected); Pen states for plugin surfaces remain frozen-scope targets |

Existing tickets keep their mechanism scope; only appearance-linked
acceptance text is re-based. #1015/#1212 shell work is `visual-change`
on top of `reuse` semantics — the clean candidate's structure work is
preserved, its Electron-pixel evidence is superseded by Pen-frame
evidence.

### 9.1 Responsibility assignment

| Item | Owning issue(s) | Note |
| --- | --- | --- |
| Shell chrome visuals: sidebar, workspace header/tab strip, pane grid/title bars, right-panel chrome, canvas insets (`pane-grid-inset`), overlays (menus, hover card, tooltip, palette, dialogs) | **#1015** (L1b re-acceptance) | Pen frames §5–§8 are the acceptance target; Electron pixel parity evidence is superseded, not FAILed |
| Token values (`Variables` → `tokens.rs`), fonts (Inter / JetBrains Mono), agent glyph/status presentation | **#1016** (L1c) | mechanism established; value/selection re-base is `visual-change` |
| Window chrome mechanics, focus/lifecycle, OS menus/captions | **#1014** (L1a) + #1045 | `reuse`; Pen OS panels are context references only |
| Clean candidate structure | **#1212** → lands under **#1015** | preserved; acceptance re-based to Pen |
| Context-menu pointer anchor / viewport bounds (#1217), terminal input/IME/selection (#1181, #1225, #1227, #1248, #1255…), daily-use conformance (#1250) | unchanged owners | `reuse` semantics; any Pen-implied visual delta lands via #1015/#1016 |
| Frozen surfaces (settings, usage, plugin surfaces, file/worktree panels, L2–L5/#1006) | frozen owners | Pen Panel Library rows are the target *when unfrozen*; no unfreeze by this program |
| Integration/collection of final Pen-vs-capture evidence | **#1081** / **#1202** programs | per §10 axes on the integration candidate |
| `JoPwB` count/action contradiction | maintainer design diff — #1315 | real-data contract wins until resolved |
| Scope-gate classifier/evidence | **#1071** lineage (#1161, #1169) | `reuse`; `canonical-layout` approvals bind both `pen-canonical.md` and the `.pen` blob itself (#1318), so any Pen edit invalidates prior approvals |

## 10. Verification mechanism (new basis)

1. **Reference**: export the applicable Pen frame(s) at 1× PNG from the
   accepted `.pen` commit. Verified access path (evidence:
   `docs/design/evidence/1309_pen_cli_access.md`): `scripts/pen/cli`
   injects only `PEN_CLI_KEY` (shared FlashBeat Infisical dev secret);
   `scripts/pen/export.sh <outDir> [nodeId …]` exports the 18 manifest
   frames or named nodes via `pen interactive -a desktop` +
   `execute({ uri, input: "Export(...)" })`. Headless `--export` cannot
   open schema-2.28 files on `@pen.dev/cli` 0.3.23. Record frame ID,
   Pen commit/blob, export digest.
   The committed lossless WebP set in `docs/design/evidence/1303/`
   plus `reference.json` is the reusable offline reference — no
   Desktop/secret access needed to consume it.
   `scripts/visual/pen-manifest.ts` (`build`/`verify`) derives and
   re-checks the Pen content identity (git blob SHA + byte sha256 of
   the `.pen`, per-export digests); `verify` is a ci.sh gate and fails
   closed on any Pen edit or export tampering.
2. **Candidate**: capture the real CPUI product window
   (`scripts/capture/cpui.sh`, `scripts/matrix/capture-shell.sh`
   legs) at the same theme (`mode` dark/light), viewport, DPR, fixture
   and state; OS chrome regions are excluded/masked (they are
   references, not in-app pixels). Record candidate SHA, fixture
   identity, capture digest.

   The macOS capture reads the named fixture's `herdr api snapshot` from
   the same isolated socket before and after the image. The observation
   carries a fixture digest only when the snapshots match. The reviewed
   contract must bind that session name and digest (`fixtureSha256`).
   The snapshot covers herdr state. The capture also compares the
   running product's resolved theme before and after the image, tied to
   the capture run, window owner's PID and build commit. A theme change
   during capture invalidates frame evidence. The same observation binds
   the canvas state, machine, workspace, active tab, visible pane IDs,
   focused pane, zoom, sidebar visibility and right-panel placement to
   the reviewed contract (`shell`). It also binds the rendered shell's
   menus, dialogs, agent hover cards, command palette and the device-add
   tooltip in composition order, with the targeted machine or item where
   available. The device-add tooltip is recorded when the engine builds
   it after hover. For the tab context menu `d8olD`, the recorded action
   order, enabled state and rendered highlight bind the reviewed
   `NVin4` variants. For the device context menu `hNwFL`, the recording
   binds the device, the Connect or Disconnect action and both items'
   rendered highlights. For the workspace context menu `nhwoS`, the
   recording binds the machine, workspace, five actions in Pen order and
   each rendered highlight. For the pane context menu `CyyNH`, it binds
   the targeted pane, Zoom or Unzoom, action order and rendered highlights.
   Edit scrollback and Clear pane retain their product operations, which
   extend the states shown in the Pen menu. Other menus' item states and surface-specific
   state still require observation through the applicable review.

   The Windows isolated verifier can export a client-area PNG with a
   `-ProbeOnly -CaptureDirectory <path>` run using its own herdr fixture.
   The capture worker joins the verification Job at process creation. If
   capture exceeds 15 seconds, the controller terminates the Job and
   checks for zero members before discarding the staged output.
   The diagnostic sidecar binds the running app's startup commit, PNG
   digest, client dimensions and DPI. It always records `present: false`
   because `PrintWindow` on the private desktop is not a presentation
   observation. The verdict CLI rejects this producer for Pen acceptance
   even if a sidecar claims presentation. This output does not qualify the
   Windows desktop route or the input/IME acceptance legs (#1233).
3. **Evaluation axes, kept separate**:
   - *Visual/structural*: independent review of structure, dimensions,
     tokens, icons and local imagery against the Pen frame — mismatch
     vs the applicable Pen node/variant is **FAIL**; intentional
     Electron-appearance differences superseded by Pen are **not**
     FAILs.
   - *Functional regression*: existing ui-conformance scenarios, RC
     checklist rows and performance evidence — unchanged axes.
   - *Semantic*: scenario assertions remain DOM/pixel-free.
4. **Aggregation**: all 18 manifest frames plus every applicable
   unlisted Panel Library state are evaluated on the integration
   candidate; ticket PRs evaluate their local slice. Averaging,
   fabricated UI, static-mockup-as-runtime PASS and unapproved design
   edits are prohibited. `scripts/visual/verdict.ts` is the
   fail-closed judge (`classifyVerdict`): it accepts only fully
   Pen-bound matching evidence and returns typed verdicts
   (`accept`, `reject-mismatch`, `invalid-unbound`,
   `invalid-stale-reference`, `invalid-state`,
   `invalid-missing-evidence`, `invalid-spec`, `blocked-not-present`,
   `blocked-review`, `invalid-old-basis`). Electron-only evidence is
   `invalid-old-basis` — the old Electron-appearance basis can never
   be visual acceptance (#1318 regression contract).
5. **Scope-gate linkage**: legacy `canonical` entries may cite this
   document, `docs/design/evidence/1303/manifest.json` or the `.pen`
   blob. They do not authorize changes. Review the applicable Pen
   references against the exact feature PR head; scope approval is
   separate from visual acceptance.
6. **OS-owned chrome hue (#1494)**: where the canonical places
   OS-rendered standard window controls inside the product window
   (macOS `HiddenInset` traffic lights), the OS paints their fill/hue
   and the app cannot and must not reproduce Pen's demo RGB. A region
   containing such controls declares `osOwnedHue` in the scenario
   (`control`, `platform`, and the `axes` — limited to
   `material`/`token`/`image` — the allowance may cover) with
   `requiresReview`. An evidence item relying on the allowance sets
   `osOwnedHueMatch: true` plus an `osControl` proof: OS build,
   effective appearance (must equal the scenario theme), active state
   (`active` must be true), the measured control hue in the product
   capture, and the sha256 + measured hue of a standard-control
   reference capture taken on the same machine under identical OS
   state. The proof is artifact-bound, not self-attested: the verdict
   CLI requires every referenced `standardCaptureSha256` to be supplied
   as a capture file whose bytes hash to that digest (extra or missing
   files fail), the capture observation must record the same `osBuild`
   (`sw_vers -buildVersion`, emitted by `cpui.sh`) and `active: true`
   for both window samples (`NSRunningApplication.isActive`). The
   verdict rejects when the two hues diverge — the measured triples
   must be exactly equal, so a product or OS-state difference is a
   defect, not an allowance. Scenario authors should scope an
   `osOwnedHue` region to the OS-control pixels (or split the region)
   so app-drawn capsule material cannot hide behind the proof.
   Geometry, structure,
   component-state, capsule background/material/padding, control
   count/order/coordinates/glyphs, titlebar drag/focus and every
   close/minimize/zoom/fullscreen behavior remain bound to the
   original contract; the allowance never covers app-drawn pixels,
   inactive-state confusion, missing controls or any other region's
   material FAIL. Where a compatible environment renders the colored
   state, literal Pen RGB evidence is still accepted and preferred.
7. **Accepted product-side divergence (#1524, ADR-0042 amendment)**:
   where the product intentionally renders chrome the Pen frame does
   not specify — e.g. tab-bar `+`/`Hide panel`/chip close controls
   whose removal would regress functionality (#1511) — the scenario
   region declares `acceptedDivergence` with the tracking `issue`,
   the exact product-side `elements` and the `axes` the allowance
   covers. An evidence item relying on it sets `divergenceMatch:
   true`, must be pen-basis `match`, and requires `independentReview`
   — automation cannot self-certify. The allowance covers only the
   named elements on the declared axes; every other geometry/token/
   structure judgment and any literal mismatch still applies. A
   literal Pen match on the same axis remains valid without the
   claim, and Pen canonical absorption of the chrome is tracked as a
   next-release improvement, not part of the allowance.

## 11. Open items

- `JoPwB` count/action contradiction — tracked as #1315, awaiting
  maintainer design diff (§8, §9.1).
- ~~Pen CLI verification~~ — done 2026-12-12: `pen status` Active,
  node export proven, `.pen` hash unchanged
  (`docs/design/evidence/1309_pen_cli_access.md`). Headless
  `--in/--export` remains blocked on schema 2.28 until the CLI editor
  catches up; the desktop-bridge interactive path is the route.
- Follow-up implementation tickets for `visual-change` items are
  filed against the owning layers (#1015 shell, #1016 rendering/input
  fonts, overlay/panel slices); they do not lift a surface freeze.
