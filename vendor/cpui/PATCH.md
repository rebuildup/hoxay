# cpui 0.1.2 local patch (hoxay #939 / #908 CPUI migration)

Vendored crates.io cpui 0.1.2 (Apache-2.0, LICENSE and NOTICE included),
selected via `[patch.crates-io]` to add one API:

`Ui::with_theme(theme, f)` in `src/ui.rs` — runs `f` with `theme` as the
current theme and restores the previous theme afterwards, **without**
marking the interface unsettled.

Why: `ui.text_input` reads control metrics, colors and radius from
`ui.ctx.theme` while its element is constructed (`Widget::show`). The
T3 `Input`/`Textarea` size rungs do not map onto cpui's three `Size`
slots, so `components/input.rs` scopes a per-instance theme clone per
widget. Routing that through `Ui::set_theme` calls
`Context::resolve_theme`, which sets `settle = true` on every theme
change — and because the scope is restored within the same build pass,
every pass ends unsettled and `Context::draw` rebuilds up to
`MAX_PASSES` (4) times per frame. Measured on `surfaces.textgen`
ready-full: ~9–25 ms/frame with `set_theme`, ~3 ms without.

`with_theme` swaps `ctx.theme` directly for the duration of the widget
construction only. `TextInput::show` captures everything it needs
(metrics via `control.font/padding/height`, colors, radius) into
`Style`/layout values while `f` runs, so layout and paint see the
restored app theme and the swap leaves no trace.

Manifest note: `[[example]]`/`[[test]]` target sections and
`[dev-dependencies]` were stripped from the vendored `Cargo.toml` (the
crate's own test suite is not part of this workspace), and an empty
`[workspace]` table was appended so the crate is not absorbed into the
hoxay workspace. `Cargo.toml.orig` keeps the published manifest.

Second addition — CSS `line-height` support for text:

`Theme::text_leading: Option<fn(f32) -> Option<f32>>` (`src/theme.rs`)
lets an app supply a per-font-size line box height, like a stylesheet's
`line-height` for each `font-size`; `Element<Text>::line_height(px)`
(`src/ui/text.rs`) overrides it per element. The resolved value is
stored on `Content::Text` and honored by single-line layout
(`Ui::text_node`), wrapped-line layout and hit-testing
(`Context::wrap_texts`, `Context::text_rows`) and paint
(`src/paint.rs`); `Ui::line_height` — used by cpui's own widgets for
row/control metrics — resolves through the same hook. With no
`line_height` and no theme hook, behavior is unchanged (natural
ascent + descent, wrapped advance `max(1.5·size, line)`).

hoxay uses this to reproduce Tailwind `text-*`/`leading-*` line boxes:
`crates/ui-cpui/src/app/story.rs::cpui_theme` installs a px→line-height
table for the `text-*` scale, and components set `line_height`
explicitly where the Web source uses `leading-*`. Upstream report:
<https://github.com/DEEIX-AI/cpui/issues/74> (filed with the opsz work;
see `vendor/cpui-render/PATCH.md`).

Third addition — CSS-faithful column cross alignment:

`Style::column()` (`src/style.rs`) defaults `cross` to
`Align::Stretch` instead of `Align::Start`. CSS `flex-col` defaults
`align-items` to `stretch`, so block-level children (including bare
text, which becomes an anonymous flex item) fill the container's
cross size; cpui's `Start` default shrink-wrapped every column child,
producing systematic width/position diffs against the web leg.
`Style::row()` keeps `Center` and `Style::stack()`/`Style::default()`
keep `Start` — overlays and leaf boxes are unaffected. Components opt
out per-container with `items_start`/`items_center`/`items_end`, same
as Tailwind `items-*`.

This is a deliberate divergence from upstream's immediate-mode
defaults rather than a bug fix, so it is hoxay-local and not reported
upstream.

Fourth addition — CSS `box-shadow` spread:

`Shadow` gains `spread: f32` (`src/style.rs`); `Style::shadow` keeps
its `(blur, offset, color)` signature with `spread = 0`, and
`Style::shadow_spread(blur, offset, spread, color)` (forwarded on
`Container` via the `styled!` macro in `src/ui/container.rs`) accepts
a CSS spread radius. `decorate` (`src/paint.rs`) folds the spread
into the shadow shape rect (inset by `-spread` on every side, size
clamped at 0) and the corner radius (`radius + spread`, clamped at 0)
before calling `Frame::shadow`, which has no spread parameter.
`Style::mix` shadow interpolation blends spread through a dedicated
`blend_shadow` helper.

hoxay uses this for `dialog-glass`'s
`box-shadow: 0 24px 64px -24px rgb(0 0 0 / 65%)` (light) /
`0 24px 72px -20px rgb(0 0 0 / 90%)` (dark) in
`crates/ui-cpui/src/components/overlays/dialog.rs`.

Upstream report for the theme API:
<https://github.com/DEEIX-AI/cpui/issues/72>.
Remove the reported patches when upstream cpui ships equivalents;
keep the column-stretch divergence regardless.

Fifth addition — CSS `box-sizing: border-box` layout:

`src/layout.rs` adds `border_w(style)` (the uniform border width from
`style.border`) and folds it into the four places padding already
participates: auto-size `fit` adds `2 * border` to the padded content
size on each axis, `grow` subtracts it from the space distributed to
children, `place_lines`/`place` inset the content origin and inner
size by border + padding, and `baseline_of` offsets the top inset and
inner height by border. Upstream cpui strokes borders *inside* the
layout bounds and never reserves space for them, so every
auto-sized bordered box came out ~2px short per axis versus the Web
leg's border-box model — the dominant residual in the story pixel
axis. With the patch, bordered containers size and place children
exactly like CSS `box-sizing: border-box` (the only model the Web
leg uses; Tailwind preflight sets it globally).

hoxay-local divergence rather than an upstream bug report: upstream's
border-inside-bounds model is self-consistent for its own widgets, and
switching the default changes every bordered element's metrics. The
patch only affects nodes whose `style.border` is set, so unbordered
layout is bit-identical.

Sixth addition — exact-width line breaking:

`Context::wrap_texts` (`src/context/text.rs`) previously wrapped and
ellipsized against `width + 0.5`, a half-pixel slack. With
cpui-render's `trak` tracking applied (see `vendor/cpui-render/
PATCH.md`), measured advances match CoreText to ~0.001px, so text that
CoreText/Chromium wraps at the true content width stayed on one line
here whenever its measure landed in `(width, width + 0.5]` — e.g.
`ui.popover` "Two agents finished their runs." (222.148px in a 222px
box). The slack is removed; wrapping and truncation now break at the
laid-out width exactly, matching CSS line breaking.

Seventh addition — unclamped float placement:

`Place::At` routes through `float_origin`, which clamps every float
`FLOAT_GAP` (4px) inside the window edges. That is correct for real
popovers, but hoxay's hidden form surrogates (Base UI visually-hidden
inputs/icons that the Web leg observes as 1×1 nodes at the literal
document origin) were landing at (4,4) instead of (0,0) — a geometry
diff on every story containing one. `Place::Exact(x, y)` places a float
at exact window coordinates with no edge clamp; only the degenerate
surrogate emitters use it.

Eighth addition — IME target for `ui.custom` (hoxay #1016 / L1c):

`CustomOptions::ime()` (`src/ui/painter.rs`) + handling in
`Ui::custom` (`src/ui/canvas.rs`): a custom element can now be the
window's input-method target. While it is the last `.ime()` element
painted in a frame, `ctx.ime` carries an `ImeTarget` for it, so the
platform delivers composition events and anchors the candidate window
at the element's bounds (last frame's rect — the same one-frame lag
the canvas caret has). Committed text and preedit still arrive through
`Input::text`/`Input::preedit`, which the terminal host already feeds
to the surface.

Why: the terminal mounts are `ui.custom` + `App::paint` elements, not
`ui.canvas`, so cpui 0.1.2 offered no way to give them IME. cpui has
no absolute positioning or margins, so an `.ime()` canvas cannot be
overlaid on the mount — the mount itself must be the target. Only the
focused mount sets `.ime()`; last-`.ime()`-wins semantics make the
single-target rule explicit.

Ninth addition — window chrome (`Options::title_bar`, ADR-0042 / #1014):

`Options::title_bar(TitleBarStyle)` (`src/app.rs`) selects the native
window chrome: `Default` keeps winit's decorated frame,
`HiddenInset { traffic_light_position }` applies the macOS
`titleBarStyle: "hiddenInset"` contract (NSWindow
`FullSizeContentView` + transparent/hidden titlebar + traffic-light
repositioning, `src/platform/apple/title_bar.rs`), and
`HiddenOverlay { height, color, symbol_color }` is the Windows
`titleBarStyle: "hidden"` + `titleBarOverlay` shape (currently the DWM
caption-color/dark-mode subset, `src/platform/windows/title_bar.rs`).
`platform::apply_title_bar` runs at window creation
(`src/app/runner.rs`) and `platform::sync_title_bar` re-applies the
mutable parts on `Resized`/`ScaleFactorChanged`/`ThemeChanged`
(`src/app/view.rs`) — the Electron `syncMacosWindowButtons` /
`syncWindowChrome` analogue.

Tenth addition — window drag regions (`Container::window_drag`,
ADR-0042): a container can declare itself a window-drag region. Its
hit rect is recorded per frame (`Context::draggables`/`drag_hits`),
and a primary press inside it calls `Window::drag_window()` during
the mouse-down event — required because winit's macOS
`drag_window` is `performWindowDragWithEvent:` on the current event.
Any other widget under the pointer keeps the press, matching
`-webkit-app-region: drag` plus implicitly interactive descendants.

Eleventh addition — display scale access (`Ui::scale_factor`,
ADR-0042): exposes the renderer's scale factor so app code can snap
raster work to physical pixels and record DPI evidence; all layout
stays in logical pixels.

hoxay-local: the Electron-canonical chrome contract
(`docs/design/cpui/window.md`) has no upstream equivalent, so this is
a deliberate divergence pending an upstream report; the vendored
crate makes it a reviewable patch surface rather than a fork.

Twelfth addition — Windows hidden caption + window controls
(ADR-0042): `Options::title_bar(TitleBarStyle::HiddenOverlay{..})`
(`src/platform/windows/title_bar.rs`) strips `WS_CAPTION` via
`SetWindowLongPtrW`/`SetWindowPos(SWP_FRAMECHANGED)` — keeping
`WS_THICKFRAME`/`WS_SYSMENU`/min/max boxes so the invisible resize
border and snap layouts survive, unlike `with_decorations(false)` —
then `DwmExtendFrameIntoClientArea` with -1 margins ("sheet of glass")
keeps the DWM frame, rounded corners and border hit-testing, and the
existing `DWMWA_CAPTION_COLOR`/`DWMWA_TEXT_COLOR`/immersive-dark
attributes theme what little non-client UI remains. `HiddenOverlay`'s
`color`/`symbol_color` are `Option<Color>`: `None` resolves to the
live `Theme`'s `surface`/`foreground`, and `apply_title_bar`/
`sync_title_bar` now take the current `&Theme` so an appearance flip
re-tints the DWM caption attributes on `ThemeChanged` (previously the
creation-time constants went stale — the documented residual is
closed). winit owns the
wndproc and exposes no `WM_NCHITTEST` hook, so drag reuses
`Window::drag_window` (it posts `WM_NCLBUTTONDOWN`/`HTCAPTION`
itself); caption buttons are app-drawn and reach the OS through new
`Ui::minimize_window`/`Ui::toggle_maximized`/`Ui::is_maximized`
(`Context` pending flags → `FrameOutput` → `set_minimized`/
`set_maximized`, maximized state refreshed from `is_maximized()` each
frame). `Ui::close_window` already existed. `HiddenInset` remains
macOS-only (dark-mode sync on Windows).

Thirteenth addition — offscreen input injection (`Context::inject_input`,
hoxay #938 / L1d): queues synthetic `Input` for the next
`Context::frame`, the test-host counterpart of the window runner
filling `input` from platform events. `#[doc(hidden)]`; per-frame
fields clear via `Input::end_frame`, held state (`pointer`, `down`)
persists until changed — matching a real press-drag-release. Used by
the isolated-session live evidence (`crates/ui-cpui/tests/`).

Fourteenth addition — focus probes (`Ui::focused_text`,
`Ui::focused_in_popup`, hoxay #908 / L1c): read-only predicates over
the per-pass focus registries — `editables` (text fields),
`menu_items` and `modal`. They reflect the current build pass, so the
app captures them after painting and applies them to chord dispatch
one frame later. Needed because `input.shortcuts` reports every key
event regardless of which widget holds focus; the Web chord guard
(`isEditableTarget` + `[role=dialog],[role=menu]` closest-checks in
`WorkspaceCanvas.tsx`) has no other CPUI analogue.

Fifteenth addition — full mouse-button edges + raw modifiers
(`Input`, hoxay #908 / L1c): `Input` gains `secondary_released`,
`secondary_down`, `middle`/`middle_released`/`middle_down`, `ctrl`
and `alt`. `app/view.rs` handles `MouseButton::Middle` press/release,
the previously-dropped Right release, tracks per-button held state,
and records the physical Control/Option keys separately from the
platform `command` shortcut modifier. Needed for SGR mouse reporting:
terminals encode all three buttons and the Ctrl/Alt/Shift modifiers;
the aggregate previously kept only primary edges, a secondary press
edge and Shift/Command.

Sixteenth addition — `TextInput::min_h` (hoxay #1024):

`Element<TextInput>::min_h(px)` (`src/ui/text_input.rs`) sets a
`min_height` floor on the framed style, applied after the
rows-derived fixed height so CSS `min-height` semantics hold (the
layout clamps a fixed height upward). hoxay's ported `Textarea`
callers pass `min-h-16` (64px); `ui.textarea`'s `multiline(3)`
computes 68px at the story theme and there was no way to express the
floor without changing the single-line inputs' `control_height`.

Seventeenth addition — IME caret override for `ui.custom`
(`CustomOptions::ime_caret`, hoxay #1034): `CustomOptions` gains
`ime_caret: Option<Rect>` (`src/ui/painter.rs`) plus the
`CustomOptions::ime_caret(rect)` builder. In `Ui::custom`'s `.ime()`
branch (`src/ui/canvas.rs`), a set `ime_caret` replaces the
element-bounds default for `ImeTarget.caret`, in the same
content-box-relative space `Painter::ime_caret` uses for canvases
(`Context::after_layout` adds the node's padding offset). The hoxay
terminal mount passes its engine-reported cell-grid anchor
(`HostRequest::ImeAnchor`) here so the candidate window opens at the
composition caret instead of the mount's top-left.

`CustomOptions` drops its `Eq` derive: `Rect` holds `f32` and cannot
be `Eq`. `PartialEq`/`Copy`/`Default` are unchanged; nothing in the
workspace relied on `Eq`.

Eighteenth addition — window-active query (hoxay #954):

`cpui_render::Renderer` stores the `set_foreground`/`set_occluded`
flags and exposes `is_active()` (`foreground && !occluded`); `Ui`
gains `window_active()` delegating to it (`src/ui.rs`). The flags
were previously write-only side effects (Apple idle-buffer
purgeable), so app code had no way to observe window focus or
occlusion. hoxay's toast auto-dismiss port needs the web's
`document.visibilityState === "visible" && document.hasFocus()`
analogue to pause `dismissAfterVisibleMs` budgets while the window
is unfocused or fully covered.

Nineteenth addition — Windows captionless `WM_NCCALCSIZE` wndproc
subclass (hoxay #1045): `platform/windows/title_bar.rs` `strip_caption`
now installs a `GWLP_WNDPROC` subclass (`captionless_wndproc`) in
addition to clearing `WS_CAPTION`, applying `SWP_FRAMECHANGED`, and
extending the DWM glass frame. Real-hardware probing on Windows 11
build 26320.10022 showed post-creation `WS_CAPTION` removal has no
effect on non-client metrics: winit's wndproc owns `WM_NCCALCSIZE` and,
because the window was created with `WindowFlags::MARKER_DECORATIONS`,
delegates it to `DefWindowProc`, so the standard frame keeps drawing a
native 31px caption above the app's own topbar. The subclass
intercepts `WM_NCCALCSIZE` only — `rgrc[0]` stays the proposed window
rect (client = whole window) or becomes the monitor work area when
`IsZoomed`, mirroring winit's undecorated path — and forwards every
other message to the original wndproc via `CallWindowProcW`; original
procs are tracked per-`HWND` in a `Mutex<HashMap>` and restored on
`WM_NCDESTROY`. `WS_THICKFRAME`/`WS_SYSMENU`/min/max box bits stay, so
native resize borders, edge-snap and the system menu are unchanged.
`windows-sys` gains the `Win32_Graphics_Gdi` feature for
`MonitorFromRect`/`GetMonitorInfoW`/`MONITORINFO`.

Twentieth addition — traffic-light placement fix (hoxay #938 L1a
real-machine verification): `position_traffic_lights` measured the
titlebar container against `[NSWindow frame].size.height` (the full
window height) instead of the titlebar strip height, so the buttons
were placed ~one window-height above the window — invisible in the
AX tree at `window.top - (frame.h - titlebar.h)` and unreachable by
synthetic clicks, while `AXPress` kept working and masked the defect.
Ported GPUI 0.2.2's `move_traffic_light` algorithm verbatim in
spirit: `titlebar_h = frame.h - contentLayoutRect.h`, per-button
`setFrame:` preserving each button's own size, and inter-button
spacing measured from the real frames (`min.origin.x -
close.origin.x`) instead of a fixed pitch. Verified on macOS real
hardware: AX frames now report on-screen positions (e.g. `zoom` at
window + ~(61,18)) and a synthetic CGEvent click on the zoom button
toggles window zoom.

Twenty-first addition — `TextInput::escape_clears` (hoxay #1015 L1b
search parity): the editor's `Key::Escape` arm unconditionally dropped
focus (`ctx.focus = None`), so an app-level "Escape clears the query"
handler could never observe the key without also losing focus. The new
opt-in flag clears the value, resets the caret, relayouts, reports
`changed`, and keeps focus — matching the canonical sidebar search
`onSearchKeyDown` (`Escape → setQuery("")`, input stays focused).
Default (`false`) preserves the stock blur-on-Escape for every other
input.

Twenty-second addition — tracked scroll areas (hoxay #1015 L1b
overflow-chevron / scroll-into-view unblock): `Ui::scroll` allocates
its `Kind::Scroll` id internally, so app code could never observe a
scroll area's offset, viewport or content extent — the canonical tab
strips' overflow chevrons and active-tab scrollIntoView had no data
source. `Ui::scroll_handle()` pre-allocates the area's id slot;
`Ui::scroll_tracked(handle)` binds the area to it (`Mode::ScrollId` →
`scroll_area_as` skips its own `next_id`, keeping the positional id
sequence consistent); `Ui::scroll_metrics(handle)` reads last frame's
`ScrollState` as `ScrollMetrics { offset, viewport, extent, overflow,
horizontal }`; `Ui::set_scroll_offset(handle, px)` queues a request in
`Context::scroll_pending`, consumed by `scroll_state` as the area next
opens so it lands on the following build pass. Pending entries are
dropped with their scroll state in the per-frame retain sweep.

Twenty-third addition — unstyled text input (`TextInput::unstyled`,
hoxay #1015 L1b search parity): the sidebar search row is a styled
hover surface with a chromeless `SidebarInput` inside it, not a framed
`ui.text_input`. `unstyled` drops the frame and padding like the
combobox-only `bare` path but keeps the plain `TextInput` AccessKit
role, so the search field stays a text field instead of being
misreported as a combobox.

Twenty-fourth addition — custom-aware base hoisting
(`Context::declare_hints`, `src/context/damage.rs`, hoxay #1015 L1b
panel-grain parity): the base-rect optimization hoists every plain
opaque background into `frame.base`, which the renderer paints before
all nodes. `ui.custom` elements paint arbitrary content in tree order
and can act as an underlay — the surface-grain layer is exactly that —
but a hoisted background always lands *under* the custom regardless of
document order, so later opaque fills (e.g. the right panel's
`bg-background`) were being covered by the grain instead of covering
it. `declare_hints` now finds the first base-layer `Content::Custom`
node and only allows hoisting for nodes before it; later backgrounds
paint inline at their tree position. Frames without base-layer
customs are bit-identical to upstream.

Twenty-fifth addition — per-placement anchor gap
(`Place::Anchored { gap }`, `src/layout.rs`, hoxay #1015 L1b menu
parity): the anchored-placement `beside` helper hardcoded `FLOAT_GAP`
between the anchor and the float, but the canonical Web menus carry a
`sideOffset` prop — `MenuPopup`/`ContextMenuContent` default to 4
(`FLOAT_GAP`), while the right-panel "+" add menu uses 6. `Anchored`
gains a `gap` field threaded through `float_origin`/`beside` (window
edge margins stay at `FLOAT_GAP`); `FLOAT_GAP` is exported so product
code can name the default. `Place::Below` is unchanged at 4px.

Twenty-sixth addition — canonical stroke icons (`Cmd::IconStrokes`,
`Painter::icon_strokes`, `src/element.rs`/`src/paint.rs`/
`src/ui/painter.rs`, hoxay #1015 L1b glyph parity): cpui-icons'
`IconName` set is a different stroke approximation family, so the
Electron canonical's `lucide-react` glyphs could not be reproduced.
`ui-cpui` now generates flattened lucide segment tables
(`scripts/icons/gen-lucide.ts` → `lucide.rs`) and paints them through
`Painter::icon_strokes`: the rect is pixel-snapped, each segment is
emitted as a round-capped `Stroke::Line` scaled from the icon grid,
and joins approximate lucide's round linejoin. Damage hashing uses
pointer+length identity of the static segment table — a given icon
always hashes identically, so repaints stay stable.

Twenty-seventh addition — IME event trace logging (hoxay #938 L1c/L1d
device verification): the `WindowEvent::Ime` arm logs each variant
(`enabled`/`disabled`/`preedit`/`commit`, preedit and commit text
truncated to 24 chars) under the existing `CPUI_TRACE` flag. Real-OS
IME verification needs winit-level evidence that `WM_IME_*` reached
the app — the app-side preedit pipeline is already covered by the
`inject_input` live test, but OS-delivered composition events are a
distinct layer only observable on real hardware.

Twenty-eighth addition — aria on containers (`Container::aria_role`,
`aria_label`, `aria_value`, `aria_range`,
`src/ui/layout/container.rs`, hoxay #1162): the `surface()`-style
canvas-sibling pattern described an AX node whose `Id` belonged to the
canvas, so `accessibility_action` recorded `ctx.clicked = canvas_id`
while the app's handlers lived on the wrapped row's `Id` — `respond()`'s
exact `ctx.clicked == Some(id)` match meant AXPress was a silent no-op
on every div-based control. Containers now carry the same aria fields
`Canvas` has and describe their **own** element node in
`Container::place` (`Mode::Plain`), so the semantic target and the
event-handler owner are the same `Id` by construction — no
coordinate hit-test substitution. `Access.disabled` follows
`ui.disabled`, `actions(role)` already refuses Click on disabled
nodes, and the modal floor in `accessibility_action` filters these
records like any other. A `Button`-role node speaks for its children
(`speaks_for_children`), so interactive widgets nested inside an
aria-button container are correctly hidden from the tree rather than
mis-targetable. Regression coverage: `ui::container::tests::
aria_click_reaches_the_containers_own_response` drives
`Offscreen` + `Context::accessibility_action` end-to-end (press →
`Response::clicked` → state change; disabled refuses; modal removes
the node). `Mode::Scroll`/`ScrollId`/`Overlay` containers do not
describe yet — they have no single handler `Id` to own.


Twenty-ninth addition — per-key committed text (`Input::key_text`,
`src/input/keyboard.rs`, `src/app/view.rs`, hoxay #1016): `KeyCode::Char`
carries the *unshifted* character (`shortcut_key` uses
`key_without_modifiers`), so the shifted symbol a key event actually
commits — `!` for shift+1, `|` for shift+\ on a JIS layout — was
unrecoverable from `Input::shortcuts` alone and terminals reported the
unshifted char to the pty. `Input` gains `key_text: Vec<String>`,
index-aligned with `shortcuts`, holding each key event's committed
text (empty when the event produced no insertable text; control chars
filtered). `end_frame` clears it with `shortcuts`. Shortcut identity is
unchanged — matching still sees the unshifted char.

Thirtieth addition — `Resizable::reset_to` (hoxay #1015 L1b
sidebar-rail parity): the canonical `SidebarRail` double-click resets
the sidebar to its default width (`onDoubleClick={resetSidebarWidth}`),
but the engine divider swallowed clicks without exposing them. The
builder carries an optional reset size; when the divider response
reports `double_clicked` (already computed by `Ui::respond`), the
first-pane value resets before the keyboard/pointer math so a same-frame
drag still wins. Default (`None`) preserves stock behavior.

Thirty-first addition — `Ui::stroke_icon` draws the generated stroke table
as a passive leaf, like built-in icons. An interactive Canvas used as a
glyph became the topmost hit, so clicking its center bypassed its parent
button. The L1b shell/sidebar use the passive primitive for decorative
glyphs, with the sidebar center click exercised by `shell_ops`.

Thirty-second addition — pointer-edge positions (`Input::pointer_edges`,
hoxay #1181): the winit adapter batches OS events per frame, so
`pressed`/`released`/`down` flags plus the single `pointer` position
cannot express "pressed at A, moved to B, released at C" when it all
lands in one frame — press/release anchors collapsed onto the latest
cursor position (terminal selection anchored at the wrong cell,
widget clicks activating the widget under the drifted point).
`Input` gains `pointer_edges: Vec<PointerEdge>` —
`{button, down, pos}` recorded in `WindowEvent::MouseInput` handlers
(`src/app/view.rs`) at event time, before later `CursorMoved` events
overwrite `pointer`. `Input::release_edges` forwards only release
edges (a press arriving while an overlay owns the pointer stays
suppressed); `end_frame` clears the vec. Consumers keep a
flag-based fallback when the vec is empty (synthetic/test input):
`Context::begin` resolves the press target (`active`), the release
target (`clicked`) and the secondary press target via
`topmost_at(hits, pos)` at the edge positions
(`src/context/mod.rs`, `src/context/pointer.rs` — `topmost` gained a
position parameter, `release`/`count_click` take the edge positions),
and `TerminalSurface::feed_pointer` replays edges in delivery order —
stepping a `pointer_move` to each edge point first because the core
derives the drag's moving end from moves, not the up edge's
coordinates — then delivers the aggregated move once at the latest
position. `PointerButton`/`PointerEdge` are exported from the crate
root. Regression coverage: `terminal_pointer.rs`
`batched_gesture_keeps_edge_positions` and
`batched_press_release_clicks_press_position_widget`.

## Pen shell fills and decorative agent marks (#1212, #1381)

`Style::bg_vertical` adds a two-stop vertical gradient using the rounded
rectangle rasterizer in `cpui-render`. The gradient participates in interaction
styles and damage hashing, and bypasses the solid background hoisting path.
`Ui::decorative_image` mounts a bitmap without installing an independent pointer
or accessibility target, so the enclosing row still owns activation.

Tab status glyphs use `Ui::decorative_drawing` for stacked, pointer-transparent
vector art. `Painter::arc` records the renderer's existing circular stroke with
its geometry and color in the damage key.

`Ui::system_dark` exposes the platform theme hint independently of the selected
window appearance, so Ghostty can resolve its own light and dark palettes.

`Text::fade_out` draws a clipped, unwrapped label with an alpha ramp across its
natural text width. The renderer applies the same physical-pixel mask to
monochrome and color glyphs, without painting over the underlying surface.

`Ui::tooltip_content` lets hoxay supply the Pen device-add tooltip's style,
placement and content and reports whether CPUI built it in the current pass. It
shares the delay, warm-hover and press handling with `Ui::tooltip`.

Application-owned context menus can use `Ui::context_menu_content` and
`Ui::menu_item_content` for the native menu focus order, keyboard
activation, dismissal, scroll bounds and accessibility roles with Pen
styling. The window adapter also maps the dedicated context menu key.

`Style::backdrop_blur` paints through the rounded box before its shadow,
border and fill. CPUI registers the clipped blur area with the renderer
so the underlying paint is available when the frame draws only damaged
regions.

For an opaque solid fill, the flat box painter composites translucent
borders over the fill before drawing the rounded edge. This matches
the Pen pane stroke and keeps the fill visible through the stroke.

`Container::aria_expanded` exposes the live state of application-owned
disclosure controls, including the agent shelf headers (#1403). The
container retains the same hit and focus identity through state changes.

## Raised shell materials (#1403)

Reuse the pane renderer's `Style::top_inset` and `Style::ambient_shadow`
from the #1015 candidate. The paint and damage passes account for the
second outer shadow, the inset band, and the full effect footprint.
Both effects participate in interaction looks.

`Style::halo` adds a centered outer glow above both drop shadows. It
shares their rounded clipping and damage accounting, and can be applied
through a focus look without changing the box geometry.

An unstyled text input also drops its default focus frame and fill when
it has a clear button or other accessories. The outer field provides
the focus treatment while the input group retains its hit targets.

`Style::border_bottom` overrides the bottom width of an existing inner
border. The search keycap uses it for a 2 px bottom edge with 1 px on the
other three edges. The override participates in interaction looks and
damage tracking.

Search uses `TextInput::text_style` for the same font and colors in
measurement, caret placement and rendering, and
`TextInput::clear_button_size` for the independent clear target and glyph
size.

`Style::centered_stroke` paints a single rounded path on the box
boundary without reserving layout space. It participates in interaction
looks and extends the paint and damage bounds by half the stroke width.
The command palette clips its contents separately from the glass
decoration, so the outer half of the stroke and the shadow can paint
outside the card.

`Style::bottom_fill` tints a band inside the rounded box, behind
content and the centered stroke. The palette footer uses this fill to
reach the inside of the lower stroke without clipping the stroke or
painting over it.

`Ui::anchored_menu_content` uses the same menu item traversal as
`Ui::context_menu_content`, with a named menu and an anchor button.
Escape and item activation restore focus to the button. hoxay's Add
Surface menu uses this path and a scrollbar for short viewports.

## Fullscreen window chrome (#1403)

The CPUI view publishes the host fullscreen state to layout.
`Ui::pointer_in_region` observes a window-space reveal area without
claiming pointer clicks or focus. Crossing its boundary invalidates
the frame even where there is no interactive widget.

On macOS the fullscreen sidebar can request AppKit standard traffic
lights at its capsule origin. The native view hides them with the
sidebar header and releases them on fullscreen exit. The OS titlebar
keeps ownership of its own controls.


`Ui::dialog_content` uses the same modal layers, Escape and scrim
dismissal, and focus restoration as `Ui::dialog` with application-provided
panel styling and an accessible name. The Pen command palette uses that
path with an unstyled `TextInput`. Its `caret_style` sets the caret ink,
height and gap before the focused placeholder. Those settings participate
in the damage key. `Ui::take_key_presses`
keeps command selection arrows out of the editor, and
`Ui::request_rebuild` settles the card layout when the query changes its
variant without replaying typing.

`Ui::focused_control` reports whether the current render pass registered
the focused widget or menu item. The terminal host uses it to keep a
previously selected pane from receiving input owned by another control;
removed widget IDs do not retain keyboard ownership.

`Ui::tooltip_at` lets a read-only tooltip choose its own anchor placement
while using the same pointer-transparent layer as standard tooltips.
The live agent hover card uses it to retain row hit ownership when
viewport clamping places the card over the trigger (#1404).

Custom tooltips also support visible keyboard focus. Escape or a pointer
press dismisses the tooltip for the current hover/focus visit. Sidebar
device-add controls stay available while their group owns keyboard focus.
`Container::keyboard_button` opts these custom-layout buttons into the
same Tab, focus ring, and Enter/Space behavior as regular CPUI buttons.

Thirty-third addition — native application menubar (`src/menu.rs`,
`src/platform/apple/menu.rs`, hoxay #1014): winit's built-in menu only
carries the app menu (About/Services/Hide/Quit), so the standard
Edit/View/Window menus did not exist — the Window menu was empty and
Enter Full Screen / Minimize / Zoom had no command path. `Options`
gains `menus: Vec<MenuSpec>`; on `resumed` the runner installs the
spec as `NSMenu`s on `NSApp.mainMenu`, replacing winit's default.
Items are either `MenuEntry::Native` (standard AppKit selectors via
the responder chain) or `MenuEntry::Command` (tag-indexed into a
`cpuiMenuCommand:` IMP injected onto the app delegate, the same
pattern as `quit.rs`; the callback proxies an `Event::MenuCommand`
into the runner). `MenuCommand::Shortcut` is pushed into the next
frame's `ctx.input.shortcuts` so menu chords take exactly the
physical-key path, with an empty committed-text entry to keep the
keyboard input vectors index-aligned; `Fullscreen` calls `toggleFullScreen:` on the
key window's NSWindow (native Space transition, not winit's
borderless fullscreen); `Quit` routes through `quit_requested` so
every window is asked first. Verified live: App/Edit/View/Window
menus render, Enter Full Screen toggles 1440x900 ↔ 1710x1074,
Minimize/restore round-trips, Quit exits cleanly.

Thirty-fourth addition — menu-command input alignment (`src/app/view.rs`,
hoxay #938): the Thirty-third addition's `MenuCommand::Shortcut`
injection pushed `input.shortcuts` and an empty `key_text` entry but no
`key_text_ranges` entry and no clipboard payload. Surfaces that order
committed text per key event (`key_text_ranges.len() ==
shortcuts.len()` gate in `terminal/surface.rs`) saw a length mismatch on
any frame containing a menu chord and dropped to the unordered path for
the whole frame; menu Paste additionally delivered no clipboard text at
all (`queue_paste` read an empty `input.text`). The injection now pushes
a `key_text_ranges` entry at the current text offset — keeping the
vectors index-aligned like the physical-key path — and runs the same
`append_clipboard_text` step for `is_paste()` chords, so menu chords
(including Edit → Paste / Paste and Match Style) take exactly the
physical-key route through ordered feeds.

Thirty-fifth addition — text-selection accessibility for inputs
(`Access::text_selection`, `Context::access_selection`,
`edit::char_ord`/`char_byte`, `TextInput` wiring,
`src/foundation/access.rs`, `src/context/mod.rs`,
`src/input/edit.rs`, `src/ui/fields/text_input.rs`, hoxay #1204):
cpui text inputs advertised only `SetValue`, so assistive technology
had no `AXSelectedText`/`AXSelectedTextRange` path — VoiceOver range
reading and AX-driven select/type fell back to synthetic keystrokes.
Editable roles (`TextInput`, `MultilineTextInput`, `PasswordInput`)
now emit a `TextRun` child carrying the displayed value (masked dots
for passwords, one selectable character per typed character) with
`character_lengths` as per-character UTF-8 byte counts, and the node
reports the editor cursor as `text_selection` in character ordinals.
`Action::SetTextSelection` is advertised alongside `SetValue` and
`Focus`; `accessibility_action` records the requested (anchor, focus)
ordinals and the widget converts them to byte offsets via
`edit::char_byte` (out-of-range ordinals clamp to the text length)
into `Cursor::span`, applied before key handling so the same frame's
input sees the new selection. Read-only inputs accept selection but
still refuse `SetValue`. Regression coverage:
`crates/ui-cpui/tests/cpui_access.rs` (ui-cpui dev-dependency
`accesskit_consumer` validates the tree the way platform adapters
consume it).
Thirty-sixth addition — custom element sub-rect damage
(`CustomOptions::damage_rects`, `Content::Custom::damage`,
`context/damage.rs`, `ui/layout/canvas.rs`, `ui/layout/painter.rs`,
`render/element.rs`, hoxay #1236): `CustomOptions` gains
`damage_rects(Vec<Rect>)` — element-local rectangles that repaint when
the content changes, instead of the whole element. The declaration is
part of the paint-entry hash (a shifted band set redeclares damage even
at a stable `revision`), and `declare_damage` emits each band as its
own `damage_next_frame` rectangle — intersected with the node's clip
and the window — so the renderer's existing per-rect partial repaint
drives band-limited repaints end to end. Sub-rects apply only when the
node existed last frame unmoved; new, moved, or removed nodes keep the
whole-rect path (a new node has no retained pixels outside its bands).
Empty `damage` is the whole-element default, so existing callers are
unaffected. Pairing: `cpui-render`'s `Frame::damage` exposes the
active pass rectangle to paint callbacks, which is how consumers skip
off-band work.


Thirty-seventh addition — surface appear/disappear fade
(`Ui::fade`, `src/ui/mod.rs`, hoxay #1552): `Ui::fade(key, on)` wraps
`Context::fade` as a `Ui`-level helper that eases a value toward 1
while `on` and back toward 0 over the theme's motion duration, and
keeps no retained state while the value rests at 0. It is the appear
transition for surfaces that mount only while open (menus, palettes,
dialogs): the first frame `on` turns true the value starts at 0, so
the overlay fades in from transparent instead of appearing at full
strength, and `theme.motion = 0` (reduce-motion, #1549) snaps straight
to 1. Consumers compose it with `Style::opacity` and an optional
offset rise.

Thirty-eighth addition — pixel-precise scroll flag
(`Input::scroll_precise`, `input/keyboard.rs`, `app/view.rs`,
`app/touch.rs`, hoxay #1603): `WindowEvent::MouseWheel` already
normalizes `MouseScrollDelta::LineDelta` (×40 px) and `PixelDelta`
into the same `input.scroll` pixel accumulator, which loses the
distinction terminals need — a trackpad's sub-line pixel deltas must
accumulate into whole rows (the Alacritty `scroll_px` model) instead
of each rounding to a full line. `Input::scroll_precise` is set when
any wheel delta in the frame was `PixelDelta` (or a finger drag via
`touch.rs`) and cleared in `end_frame` beside `scroll`/`scroll_x`.
Frame-mixed deltas report precise if any contributor was — consumers
that need per-event kinds see the coarser answer, which only ever
*delays* a line boundary, never invents one.

Thirty-ninth addition — programmatic text-input selection
(`Ui::focus_and_select_all`, `src/ui/mod.rs`, hoxay #1757): focus a
text input and select its value using the same one-shot selection path
as Tab navigation, without synthesizing keyboard events.

## Repository conformance adjustments (guard 0.1.4, hoxay #1232)

Non-functional changes made so the vendored tree satisfies the
repository-wide tracked-file rules. Upstream content is otherwise
unchanged; re-syncing from upstream must re-apply these:

- `README.md` renamed to `README.upstream.md` (AG-DOC-002: only the
  repository root may carry a `README.md` basename).
- Relative doc links that point outside the vendored subset
  (`crates/cpui-icons`, `CHANGELOG.md`, `.github/*`) rewritten to
  absolute `github.com/DEEIX-AI/cpui` URLs (AG-SOT-001: locators must
  resolve).
- Test fixtures and doctest examples using `/home/<user>/` or
  `/Users/<user>/` path shapes rewritten to `/srv/` and `~/`
  (AG-PORT-001: machine/user-specific absolute path shapes are banned
  in tracked files). Assertions are unchanged — the fixtures only need
  *a* path, not a specific one.
