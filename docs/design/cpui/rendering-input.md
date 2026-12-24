# CPUI rendering & input contract (L1c)

Canonical contract for font resolution, IME, pointer capture, focus and
clipboard on the CPUI product path, derived from the shipping web/Electron
implementation (`web/src/index.css`, `web/src/components/pane/terminal.tsx`,
`web/src/shell*`). Layer gate: #1016 under #908. Depends on L1b
(`docs/design/cpui/app-shell-layout.md`) and, for the font and IME
mechanisms, on the vendored cpui line merged via #984.

## 1. Font resolution

**Authority note (ADR-0043, #1309):** the Pen `Variables` fix
`font-ui` = Inter and `font-mono` = JetBrains Mono as the CPUI typeface
canonical (`pen-canonical.md` §3). The Electron system-font stack below
remains the semantic reference for the web leg; CPUI font *resolution*
mechanics (fallback order, metrics, IME caret) are unchanged, but the
resolved families for the product visual are the Pen values — a
`visual-change` item owned by the L1c follow-up tickets.

The web app resolves text through CSS custom properties
(`web/src/index.css:79-83`):

- sans: `-apple-system, BlinkMacSystemFont, "Inter Variable", "Segoe UI",
  system-ui, sans-serif`
- mono: `ui-monospace, "SF Mono", "SFMono-Regular", Menlo, Consolas,
  "Liberation Mono", monospace`

Type scale includes fractional sizes down to `--text-5xs` (0.4375rem) with
explicit line-height pairs.

Contract for CPUI:

- The same family stacks are the resolution order; the first family that
  resolves a face with the requested weight/style/coverage wins, then the
  stack's fallbacks, then the generic kind default. This mirrors
  `FontSet`/`FontStack` semantics in the vendored cpui-render
  (`vendor/cpui-render/src/text/fonts/font.rs`).
- Variable-font axes must be honored: `opsz` is pinned to the render size
  (vendored cpui-render patch; `font_probe` test guards it on macOS where
  the default UI font has an `opsz` axis), `wght` maps the requested
  weight, `ital`/`slnt` map style.
- CJK and other coverage gaps fall through to the next family in the
  stack per-glyph (shaping runs are segmented by resolved face, matching
  `FontStack` fallback chaining).
- Wrapping and line-box metrics come from the shaped runs of the resolved
  faces; there is no separate CSS line-height contract — CPUI line height
  is the font's own metrics at the render size (the `Ui::with_theme`
  line-height support vendored in `vendor/cpui`).
- Fallback selection is part of the contract: when the primary family is
  absent (e.g. "Inter Variable" on a machine without it), resolution must
  pick the next stack entry deterministically and record nothing — the
  web path has no telemetry for this either.

Known defect this contract retires: crates.io cpui-render 0.1.2 fails to
load the SF Pro variable font and falls back to Helvetica, making text
~4–8% narrower and producing the systematic geometry/pixel FAILs tracked
in #936. The vendored stack resolves the family candidates correctly.

### Runtime terminal font size

Ghostty 1.4.0's default terminal font actions are a separate contract from
pane zoom (#1250, #1251): Cmd+= / Cmd++ increase, Cmd+- decreases, and
Cmd+0 resets on macOS; Ctrl replaces Cmd on Windows. Only the focused
terminal consumes these chords. Overlays and IME composition retain input
ownership; Alt and extra command/control modifiers do not trigger them.

The adjustment belongs to the mounted pane, survives hiding/switching,
and resets to its initial `SurfaceConfig.font_size`. It is transient:
it does not rewrite preferences or the Ghostty configuration. Size bounds
follow Ghostty's surface actions (1–255). This does not add arbitrary
custom Ghostty keybinding execution or import its font-size configuration.

Font changes invalidate both drawing and the font-dependent measurement.
Glyphs, cell metrics, cursor/IME geometry and attach `terminal_resize`
use the new size; the PTY/session identity and user input stay unchanged.
An offscreen test establishes only that host/scene contract, not native
OS chord delivery or managed-deployment acceptance.

## 2. IME

The web terminal receives IME composition inside the engine surface and
commits composed text through the attach stream (PaneTerminal.tsx: "IME
commits" are part of the encoded input path; engine replies and host
requests include `ImeAnchor`/`ImeView`/`ImeViewHide`).

Contract for CPUI:

- Composition state lives in the vendored cpui input-method path:
  `ui.canvas(..).ime()` marks the element that receives composed text and
  `ui.ime_on(&response)` yields the in-flight `Ime` for the focused
  element. Anchor position comes from the element's bounds; view/hide
  follow focus changes.
- The terminal mount (`ui.custom` + `App::paint` in `terminal_host.rs`)
  cannot itself be the IME canvas. The contract resolution is an
  input-forwarding overlay: a zero-impact `ui.canvas().ime()` sibling
  owned by the focused pane's mount collects `Ime::text()` commits and
  feeds them into the same path as typed keys (`decode_client_frame` →
  `SessionHub::handle_frame`), preserving ordering with surrounding
  keystrokes. Anchor rectangles are the terminal cell grid origin of the
  focused pane.
- Preedit (composition underline) rendering is engine-side in the web
  path; on CPUI the marked text is drawn by the host as an overlay —
  `feed_input` drives `composition_start`/`composition_end` from
  `Input.preedit`/`Input.text` transitions (the GPUI leg's
  `replace_and_mark_text_in_range`/`replace_text_in_range`/
  `unmark_text` parity), the engine's `ImeView`/`ImeViewHide` requests
  latch per mount, and `TerminalHost::paint` draws the preedit mirror
  at the reported surface-local origin above the cell grid (issue
  #1034, the `.ghostty-composition` div equivalent). herdr still sees
  only committed text either way.
- Layout constraint (verified on the vendored line): cpui has **no
  absolute positioning and no margins** (`style.rs` exposes only flex
  sizing/inset-free layout), so the `.ime()` canvas cannot be overlaid
  on the `ui.custom` mount by coordinates. **Resolution implemented**:
  vendored patch `CustomOptions::ime()` (vendor/cpui/PATCH.md, eighth
  entry) lets the custom mount itself be the frame's IME target — the
  focused mount claims `ctx.ime`, composition commits/preedit arrive
  through `Input::text`/`preedit` into the existing `feed_input` path.
  Last-`.ime()`-wins semantics enforce the single-target rule: only the
  host-focused mount sets the option. The candidate-window caret is the
  engine's cell-grid anchor: `ImeAnchor` latches per mount and
  `mount_element` passes it as `CustomOptions::ime_caret` (PATCH.md
  seventeenth entry) in the content-box-relative `ImeTarget.caret`
  space — one frame of lag, same as the paint-rect cache. The anchor
  and the `ImeView`/`ImeViewHide` overlay origin are **re-derived every
  tick while a composition is active** (issue #1644): host-driven
  scroll, resize/reflow, cursor motion and font/color changes move the
  caret cell after `composition_start`, so the core re-emits the
  geometry effects only when the derived values change — the candidate
  window and preedit mirror track the live caret instead of the
  composition-start latch. `ImeView`/`ImeViewHide` drive the
  marked-text overlay described above.

## 3. Pointer capture

Web: mouse reports are encoded by the engine and sent over the attach
stream; link activation uses a capture-phase `pointerdown` listener
(PaneTerminal.tsx:661) so drags starting on links still track.

Contract for CPUI:

- `HostRequest::PointerCapture` is satisfied by `ui.grab(&response)`
  (vendored cpui `ui.rs:452`): while grabbed, pointer move/up events keep
  flowing to the capturing pane's mount even outside its bounds, matching
  DOM pointer capture semantics.
- Mouse encoding itself is unchanged — `TerminalAttach`/`TerminalSurface`
  already encode SGR mouse sequences from the cached paint rect
  (`terminal_host.rs` `feed_pointer`/`feed_wheel`).
- Button coverage (implemented): the vendored `Input` patch (PATCH.md
  "Fifteenth addition") gives press/release edges and held state for
  all three buttons plus raw `ctrl`/`alt`; `feed_pointer` sequences
  them into `pointer_*`/`wheel` calls, and drags report the held
  button. Multi-button chords collapse to one held button — SGR has
  no bitmask slot, matching what the encoding can express.

## 4. Focus model

Web: `surfaceRef.current?.focus()` on pointerdown plus a `pane.focus` rpc
(PaneTerminal.tsx:632-640); keyboard input goes to the focused surface.

Contract for CPUI:

- Exactly one pane mount holds keyboard focus at a time (the
  click-focused pane tracked by `TerminalHost`). App-level chords are
  resolved before terminal forwarding; the palette-open guard mirrors the
  `[data-command-palette]` DOM check.
- `HostRequest::Focus` is host-side focus: setting the flag focuses the
  corresponding mount's canvas response; there is no separate OS-level
  focus call because CPUI dispatches keys to the focused element.
- Focus loss (click elsewhere, overlay open, window blur) must route
  through the same single-owner rule — no two mounts may both accept
  text.
- Chord guard producer (implemented): `Ui::focused_text()` +
  `Ui::focused_in_popup()` (vendored cpui, PATCH.md "Fourteenth
  addition") classify the framework-focused widget as
  `FocusTarget::EditableText`/`Other`; the host-side terminal focus
  flag maps to `FocusTarget::Terminal` — the `.ghostty-input`
  exemption, since `is_editable_target` is false for it. Probes are
  captured after paint and applied one frame later (the registries
  only fill during the pass). Window blur needs no producer: an
  unfocused OS window receives no key events, the same delivery
  boundary Electron relies on.

## 5. Clipboard

Web: `navigator.clipboard.writeText` for copy-out (selection commit,
OSC 52-style engine writes, bell/link flows — PaneTerminal.tsx:251-276);
paste enters as bracketed-paste input on the attach stream (issue #584
notes what follows a paste is typing).

Contract for CPUI:

- Copy-out already works: selection commits call `ui.copy_text`
  (`terminal_host.rs`). Engine-requested clipboard writes map to the
  same call.
- Paste-in is the gap: there is no read path. The contract adds a
  paste chord (Cmd/Ctrl+V, matching the web paste gesture) that reads the
  system clipboard once and injects the text as a paste input sequence on
  the focused pane's attach stream — bracketed-paste wrapping when the
  pane's mode flags allow, per the #584 semantics. Reads must be
  user-gesture-initiated only (no polling).

## Verification

- Font: story-eval geometry/pixel axes on the vendored line (the #936
  residual class must not regress); `font_probe` guards `opsz` on macOS.
- IME/pointer/focus/clipboard: exercised in the #938 isolated-session
  terminal evidence (L1d) — real composition, drag-outside capture,
  single-focus, and paste round-trips recorded against a test herdr
  session, never the user's live session.
