# CPUI window contract — L1a foundation (issue #1014, program #908)

Canonical contract for the native window the CPUI product host must
present, derived from the shipping Electron implementation
(`web/desktop/main.ts`, T3 Code `DesktopWindow.ts` @ `9cc4018c`, ADR-0008 §1.3).
This is the L1a gate document referenced by
`docs/migration/layer-gates.md`: every row is a requirement with its
status (`established` / `divergence` / `open` / `deferred`) and evidence.
A `divergence` is an accepted, recorded difference with its basis — it
is not a pass; unresolved `open` rows block L1a.

Scope note: this contract covers the **window frame and lifecycle** only.
Content layout inside the window is L1b (`docs/design/ux/app-shell.md`);
painting and input are L1c; the terminal surface is L1d.

**Authority note (ADR-0043, #1309):** window *metrics, lifecycle and
native behavior* remain Electron-derived (they are semantics, not
appearance). The visual reference for window modes — Windows
windowed/maximized/fullscreen (`B1BIYI`/`IvaOi`/`Po1RF`), macOS
fullscreen hover-reveal (`rN8DH`) and the OS state panels — is the Pen
document (`pen-canonical.md` §6). OS menu bar/desktop/taskbar pixels
are context references and are never drawn in-app.

## 1. Window metrics

| Requirement | Electron canonical | CPUI (`hoxay-cpui`) | Status |
| --- | --- | --- | --- |
| Content size | 1440×900 (`web/desktop/main.ts` `BrowserWindow`) | `Options::size(1440,900)` | established |
| Minimum size | 960×600 | `Options::min_size(960,600)` | established |
| Resizable | default resizable | `Options::resizable` default `true` | established |
| Title | `"hoxay"` | `Options::new("hoxay")` → `title: "hoxay"` | established |
| Background before first paint | `backgroundColor` synced to `nativeTheme` (`#000`/`#fff`) | theme `background` from `cpui_theme`; pre-first-frame background is the winit/cpui default — sub-frame flash not separately controllable | divergence (recorded: single-frame, no persistent wrong color) |

## 2. Titlebar / window chrome

Electron uses a **client-side-hidden titlebar**:

- macOS: `titleBarStyle: "hiddenInset"` — standard window buttons
  (traffic lights) overlaid inside the 52 px topbar at
  `x=16, y=19`; `disableAutoHideCursor: true`.
- Windows/Linux: `titleBarStyle: "hidden"` + `titleBarOverlay`
  (`color #01000000`, `height 40`, `symbolColor` synced to theme).
- `syncMacosWindowButtons` re-centers traffic lights on zoom change;
  `syncWindowChrome` re-applies overlay colors on theme change.

cpui 0.1.2 upstream exposes **no titlebar API**. The resolution is
**ADR-0042**: cpui is vendored into `vendor/cpui` and patched with a
`TitleBarStyle` option (`Default` / `HiddenInset` / `HiddenOverlay`)
plus an element-level `Container::window_drag()` drag-region API —
the Electron `titleBarStyle`/`app-region` contract made native.

| Requirement | CPUI (`hoxay-cpui`) | Status |
| --- | --- | --- |
| macOS `hiddenInset` + traffic lights at (16,19) | `Options::title_bar(HiddenInset{traffic_light_position:(16,19)})` → NSWindow `FullSizeContentView` + transparent titlebar + button repositioning (`vendor/cpui/src/platform/apple/title_bar.rs`); `hoxay-cpui` sets it under `cfg(macos)` | established (darwin; fresh smoke at HEAD 2026-12-16 + Dec-4 interactive probe, §6) |
| Drag regions (`-webkit-app-region: drag`) | `Container::window_drag()`; press inside the region with no widget claim calls `Window::drag_window()` during the mouse-down event. Wired on the native-height titlebar strips outside fullscreen | established (darwin-verified — Dec-4 interactive probe: drag_region_move PASS) |
| Traffic-light re-centering on zoom/theme | `platform::sync_title_bar` re-places the buttons on `Resized`/`ScaleFactorChanged`/`ThemeChanged` (Electron `syncMacosWindowButtons`/`syncWindowChrome` analogue) | established (darwin-verified — Dec-4 probe: zoom/restore traffic-light re-centering PASS) |
| Traffic-light fill/hue ownership | The standard close/minimize/zoom buttons are AppKit-rendered inside `HiddenInset`; their fill/hue is painted by the OS, not the app. Visual acceptance binds the platform-native state — product control hue must equal the same OS build's standard control under identical appearance/active state, proven by `osControl` evidence + independent review (#1494, `pen-canonical.md` §10.6). Custom-drawn substitute buttons and whole-capsule masking remain rejected | contract (mechanism in `scripts/visual/verdict.ts`; host evidence per #1494) |
| Windows `hidden` + `titleBarOverlay` | `HiddenOverlay` keeps `WS_CAPTION`/`WS_THICKFRAME`/`WS_SYSMENU` (DWM frame, snap, resize hit-testing survive) and a `GWLP_WNDPROC` subclass intercepts `WM_NCCALCSIZE` so the client area covers the whole window — zero caption inset (`vendor/cpui/src/platform/windows/title_bar.rs`). DWM glass + theme-following caption/text colors (`Option<Color>` → live `Theme` surface/foreground); caption buttons are app-drawn in `shell.rs` (`Ui::minimize_window`/`toggle_maximized`/`is_maximized`/`close_window`). `hoxay-cpui` sets `HiddenOverlay{height:40, color:None, symbol_color:None}` under `cfg(windows)` | **verified on real hardware** — device-lab-win (DESKTOP-C61FV95, Windows 11 26320.10022) interactive probe `cpui-windows-verify.ps1` → `docs/design/evidence/938_windows_verify_1046_nccalcsize.json`: **13/13 PASS** — `no_caption_inset` (client origin == window origin), thick-frame/minmax/sysmenu styles kept, DWM immersive dark, app-drawn maximize/restore/minimize all fire, header drag region moves the window. Defect history: #1045 (native 31px caption bar — post-creation `WS_CAPTION` clearing ignored by winit's `MARKER_DECORATIONS`→`DefWindowProc` NCCALCSIZE path; fixed by the subclass, #1046) |
| Theme-change overlay color sync | `platform::sync_title_bar` fires on `ThemeChanged`; `HiddenOverlay.color`/`symbol_color` are `Option<Color>` — `None` resolves `theme.surface`/`theme.foreground` at apply time, so an appearance flip re-tints the DWM caption attributes with no app-side work (the Electron `titleBarOverlay` colors *are* the theme tokens here). macOS re-places traffic lights on the same event | established (code path + compile-verified both targets; Windows runtime check rides the CI smoke) |

`crates/ui-cpui/src/chrome/window_state.rs` computes the geometry half (topbar
height, control insets, titlebar-content-left); its `OverlayGeometry`
producer stays unpopulated — on Windows the overlay band is entirely
client-drawn and `HiddenOverlay.height` follows the product constant
(`PRODUCT_TOPBAR_HEIGHT`), so there is no OS-reported rect to feed it; on macOS
the traffic-light position is supplied natively.

The Pen window-mode work retains 52 px for macOS and uses 40 px for the
Windows product topbar. Fullscreen keeps the workspace header visible and
reveals the sidebar controls on pointer entry. Windows keeps the caption
reachable across the revealed top row. The earlier native smoke and hardware
evidence above covers the window mechanism. Native presentation of the new
window-mode states is L1b presentation scope (#1015); L1a claims the
window mechanism only.

## 3. Window operations

| Requirement | Electron | CPUI | Status |
| --- | --- | --- | --- |
| Minimize / maximize / zoom / fullscreen | native controls + menu accelerators | decorated frames: native controls; `HiddenOverlay` (Windows): app-drawn caption buttons → `Ui::minimize_window`/`toggle_maximized`/`is_maximized` + `Ui::close_window` (`FrameOutput` → `set_minimized`/`set_maximized`); `HiddenInset` (macOS): native traffic lights | established — mechanism differs per §2; both OS legs verified on real hardware (#1045/#1046, evidence §6) |
| Close | `win.close()`; last window exits app | `App::close_requested` default `true`; runner quits after last window (`runner.rs`) | established — Electron performs no app-quit confirmation, so default-allow is parity |
| Resize propagation | renderer relayout on resize | winit `Resized`/`ScaleFactorChanged` → `renderer.resize()` + redraw (framework) | established at framework level; product reads `ui.window_size()` per frame |
| Min-size enforcement | `minWidth/minHeight` | `Options::min_size` enforced by platform | established |
| Reveal timing | `show:false` until `ready-to-show`, 10 s fallback show | no equivalent API — window is visible from creation; first frame paints on create (`DRAW_ON_CREATE`) | divergence (recorded: no stuck-load invisible-app failure mode exists because there is no async page load) |
| Menu bar | `autoHideMenuBar: true` (Windows/Linux menu hidden until Alt) | macOS: `Options::menus` installs the standard App/Edit/View/Window `NSMenu` set on `NSApp.mainMenu` (vendor patch Thirty-third, `src/menu.rs` + `platform/apple/menu.rs`); `MenuEntry::Command` chords re-enter the input pipeline as shortcuts, `Native` items use AppKit selectors, `Fullscreen`/`Quit` route through the window/quit paths. Windows/Linux: no application menu | established on macOS — the standard menu set is the `autoHideMenuBar` contract (menu-bar visibility itself is a system setting); Windows/Linux no-menu divergence recorded — menu chords are app-level keymap scope (L1c/L5) |

## 4 Focus / lifecycle / appearance

| Requirement | Electron | CPUI | Status |
| --- | --- | --- | --- |
| System dark/light | `nativeTheme.shouldUseDarkColors` + `ThemeChanged` → `syncWindowChrome` | `Appearance::System` default + `watch_appearance`/`ThemeChanged` auto-switch (`platform.rs`) | established |
| App-level appearance modes | settings appearance incl. non-system modes | persisted `appearance_mode` wired through `apply_window_appearance` → `ui.set_appearance` (`product.rs`, 2026-12-13) | established |
| Focus / blur events | `BrowserWindow` focus/blur | framework tracks occlusion/focus internally; **not exposed to `App`** | deferred (L1c; basis: needed only if a contract requires focus-reactive UI; terminal wake/IMD re-place is framework-internal) |
| Multi-window | single `BrowserWindow` | single `Window::MAIN`; `open_window` API unused | established for current scope (product is single-window; recorded so a second window is a deliberate future contract change) |

## 5. DPI / scale

| Requirement | Status |
| --- | --- |
| Logical-pixel layout | established — all cpui geometry is logical px; pixel snapping uses `frame.scale()` (icon/selection paths in `paint.rs`) |
| Scale-factor observability | established — `Ui::scale_factor()` exposes the renderer scale; `hoxay-cpui` records `window.scale=N` as a startup mark |
| Per-OS scale contract evidence | established (both OSes) — macOS: `cpui-window-smoke.sh` asserts a positive `scale_factor` in the evidence JSON (latest: `2.0`, Retina darwin-arm64). Windows: `windows-native.yml` "CPUI window runtime smoke" asserts the same ordered marks + positive `window.scale` on `windows-latest` — first run PASSED, `scale_factor: 1.0` (run 47073097005) |

## 6. Evidence

- Real-window smoke: `scripts/window/cpui-smoke.sh` launches
  `target/debug/hoxay-cpui`, asserts the ordered startup marks
  (`app.init` → `window.open` → `view.firstFrame`) on stderr, keeps the
  process alive, then terminates it. Latest run record:
  `docs/design/evidence/1014_window_smoke_darwin_arm64.json`
  (fresh run at `61df5651`, 2026-12-16: ordered marks, scale 2.0).
- Framework facts cited from `cpui-0.1.2` sources
  (`app.rs` Options/App trait, `app/runner.rs` create/resize,
  `app/view.rs` Resized/Focused/Occluded/Ime handling, `ui.rs`
  `window_size`/`set_title`/`set_themes`).
- Windows runtime leg: `.github/workflows/windows-native.yml` step
  "CPUI window runtime smoke" launches the bundled
  `hoxay-cpui-windows-x64/hoxay-cpui.exe` on `windows-latest`, waits for
  `startup.view_firstFrame` on stderr (90 s deadline), requires the
  process alive after a bridge-mark grace window, then asserts the same
  ordered-mark + positive-scale contract as the macOS smoke. This leg
  is owned by #1014 — it verifies the `HiddenOverlay` creation path and
  first-frame render on real Windows, independent of #1007 packaging.
  Lesson learned on real hardware (#1045): the CI smoke proves the
  path executes but cannot see chrome defects — a Windows 11
  build 26320 probe found the native caption bar still drawn; the
  `WM_NCCALCSIZE` subclass fix (#1046) was then verified interactively
  on the same machine via `scripts/verify/probes/cpui-windows.ps1` (scheduled
  task in the interactive session; SSH lands in session 0): 13/13
  checks PASS — evidence
  `docs/design/evidence/938_windows_verify_1046_nccalcsize.json`.

## 7. Exit criteria for L1a

- §2 titlebar decision recorded (ADR or accepted-divergence entry).
- §3/§4 `open` rows resolved or re-scoped with basis.
- Smoke evidence re-run on macOS after any chrome change.
- Windows runtime evidence comes from the `windows-native.yml` smoke
  owned by this contract — **not** deferred to #1007. #1007 is
  packaging (bundle/install/switch); L1a verification must not depend
  on it, and #1007's Windows leg in turn consumes this contract's
  chrome rather than defining it. The earlier "Windows leg lands with
  #1007" wording created that cycle; it is resolved here.
