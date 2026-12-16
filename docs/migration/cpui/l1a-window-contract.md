# L1a acceptance contract — native window (issue #1467, layer #1014, program #908)

L1a is the native-window foundation: the real CPUI window must present
the Electron-derived window contract — metrics, native chrome,
operations, application menu, window-mode visuals, focus/lifecycle and
DPI — verified on real windows on both OS legs, with every divergence
recorded with its basis. Content layout inside the window is L1b
(`docs/design/cpui/app-shell-layout.md`), painting/input is L1c
(`docs/design/cpui/rendering-input.md`), the terminal surface is L1d
(#938). Story rectangles, fixture captures and offscreen renders never
substitute for real-window evidence (program #908 acceptance rule).

This document is the acceptance contract an independent reviewer checks
before an `acceptance` record for `L1a: partial -> accepted` is
installed in `docs/migration/cpui/layer-state.json` (mechanism: #1071,
`scripts/scope/check-cpui.ts`). Each criterion names its evidence and
the command or artifact that re-verifies it on the candidate SHA under
review. The layer-gate ledger rows live in
`docs/migration/layer-gates.md` §L1a; the design contract is
`docs/design/cpui/window.md` (its §7 exit criteria are normative here).

## Canonical references (fixed inputs, not L1a outputs)

| Input | Role |
| --- | --- |
| Electron `desktop/main.ts` + T3 Code `DesktopWindow.ts` @ `9cc4018c` | window metrics, chrome, operations, menu semantics canonical (ADR-0008 §1.3) |
| `docs/design/cpui/window.md` | L1a design contract — per-row status + §7 exit criteria |
| `docs/design/cpui/pen-canonical.md` §6 + committed Pen export (`docs/design/evidence/1303/`) | window-mode visual/structural canonical (ADR-0043, #1309): `B1BIYI`/`IvaOi`/`Po1RF` Windows modes, `rN8DH` macOS fullscreen hover-reveal, `ESIWs` sidebar header variants, `wcOq9` caption cluster, OS state panels (`pWwC0`/`blyak`/`qMTbV`/`u38tV1`) |
| ADR-0042 (`vendor/cpui` titlebar patch) | the sanctioned mechanism for hiddenInset/HiddenOverlay chrome |

**Supersedure note:** `window.md` §3 records "no application menu" as an
accepted divergence. The 2026-12-12 #1014 requirement (real-usage
counterexample: empty Window menu, fullscreen inert) made the standard
OS application menu a **required** contract — the divergence row is
withdrawn for the menu-bar item; menu *shortcuts* remain app-level
keymap scope (L1c/L5). `window.md` §4 focus/blur `open` row is resolved
by recorded disposition in C6 below.

## Acceptance criteria

### C1 — Window metrics and creation contract

The product window presents the Electron metrics contract on both OS
legs: content size 1440×900, minimum 960×600, resizable, title `hoxay`,
system appearance default, single main window.

Evidence: `Options` in the product entry
(`crates/ui-cpui/src/bin/hoxay-cpui.rs` /
`crates/ui-cpui/src/app/product.rs`), smoke evidence JSONs
(`docs/design/evidence/1014-window/`,
`docs/design/evidence/938-live/` startup marks), and the ordered
startup-mark assertions in `scripts/window/cpui-smoke.sh` +
`.github/workflows/windows-native.yml` "CPUI window runtime smoke".

Verify: re-run `scripts/window/cpui-smoke.sh` on the candidate and
inspect the emitted evidence JSON (ordered `app.init` → `window.open` →
`view.firstFrame` → `bridge.*` marks, positive `window.scale`).

### C2 — Native chrome contract per OS

- **macOS**: `hiddenInset` titlebar — standard traffic lights at
  (16,19) inside the topbar, drag regions (`window_drag()`) on the
  titlebar strips outside fullscreen, traffic-light re-centering on
  zoom/theme (`sync_title_bar`).
- **Windows**: `HiddenOverlay` — zero caption inset via the
  `WM_NCCALCSIZE` subclass (#1046), `WS_CAPTION`/`WS_THICKFRAME`/
  `WS_SYSMENU` retained (DWM frame, snap, resize hit-testing), DWM
  glass + theme-following caption/text colors, app-drawn caption
  buttons (minimize/maximize-restore/close) on the header drag strip.

Evidence: `vendor/cpui` patches (ADR-0042,
`vendor/cpui/PATCH.md`), `crates/ui-cpui/src/chrome/window_state.rs` +
`shell.rs::caption_buttons`, hardware probe
`docs/design/evidence/938_windows_verify_1046_nccalcsize.json` (13/13),
macOS probe `docs/design/evidence/938_macos_verify_traffic_light_fix.txt`,
CI smoke run on `windows-native.yml`.

Verify: the committed probe JSONs/txt show every check PASS at the
candidate-equivalent build; CI smoke re-runs on the candidate SHA.

### C3 — Window operations contract

Minimize / maximize / zoom (toggle maximize) / fullscreen enter-exit /
close / resize propagation / minimum-size enforcement behave per the
Electron contract on **real windows on both OS legs** — not offscreen
assertions alone. Interactive verification must cover: caption button
clicks (Windows app-drawn; macOS traffic lights incl. zoom
click-toggle), menu/keyboard-initiated fullscreen round-trip with
layout + PTY resize following, close → `App::close_requested`
default-allow parity (no app-quit confirmation, Electron parity),
resize reaching `ui.window_size()` and the terminal cell grid.

Evidence: Windows 11 hardware probe JSON (C2), macOS interactive
probe `938_macos_verify_traffic_light_fix.txt` (drag move, zoom click,
zoom/restore re-centering, traffic-light presence), window-mode
implementation `chrome/shell.rs` (`is_fullscreen`, `set_fullscreen`,
`fullscreen_header_revealed`), and the real-window managed-distribution
runs recorded on #1014 (macOS arm64 1440×900 @2× lifecycle
close→restart→PTY/shell-PID restore; Windows 11 build 29716 isolated
interactive run with frame-log correlation).

Verify: probe artifacts exist at the pinned SHA and every check PASS;
where a check was run pre-merge, the candidate must re-run the same
probe script (`scripts/verify/cpui-windows.ps1`,
`scripts/verify/cpui-macos.swift`) or an equivalent recorded run.

### C4 — Application menu contract

The standard OS application menu exists and functions — no in-app
mock substitution:

- **macOS**: standard App/Edit/View/Window menu set with correct
  roles/accelerators, including View → Toggle Full Screen (`⌃⌘F`) and
  File → Close Window wired to `performClose:` → winit
  `CloseRequested` (same path as the standard close button).
- **Windows**: native window menu (Alt+Space) including Toggle Full
  Screen, routed to the same fullscreen operation; caption/menu close
  requests flow through `App::close_requested`.

Evidence: vendored cpui menu support + `hoxay-cpui` menu
installation, PR #1224 (macOS menubar) and its merged successor,
Windows menu candidate evidence on #1014, menu unit/spec tests
("メニュー仕様2件" recorded on #1014), and real-window menu
invocation evidence (actual menu open/activation on each OS, not
synthetic events only).

Verify: contract doc names the merged implementation SHA(s); reviewer
confirms menu items/actions match the Electron `Menu` template roles
(recorded on #1014) and that real-window invocation evidence exists
for both OS legs.

### C5 — Window-mode visual contract (Pen)

Window modes follow the Pen canonical, not invented layouts:

- Windows windowed/maximized/fullscreen: `B1BIYI`/`IvaOi`/`Po1RF` —
  40 px product topbar, caption cluster `wcOq9` (three 46×32 px
  targets, min/max-or-restore/close, restore = 12 px overlapping-window
  glyph `uFfYH`), rightmost placement tracking right-panel dock state.
- macOS fullscreen: `rN8DH`/`ESIWs` — header hidden at height 0
  (`Q5WZp6`), pointer-entry hover reveals the 52 px capsule (`tEm92`)
  carrying native traffic lights + wordmark + sidebar controls; leaving
  restores hidden state.
- Windows fullscreen: hidden variant (`kgoP6`/`AW437` analog), top-row
  hover reveals 40 px header while caption stays reachable.

Evidence: `chrome/shell.rs` (`fullscreen_header_revealed`,
`caption_buttons`), `chrome/sidebar.rs` (`header_capsule`), same-state
Electron↔CPUI capture matrix `docs/design/evidence/shell-matrix/`
(+ `shell-matrix-1212/`), offscreen window-mode comparison captures
recorded on #1014 (SHA-256 `dcab0dd6…`, `f429c74c…` manifests), and —
required before acceptance — **same-condition real-window captures**
of each window mode on both OS legs compared against the Pen frames
(mean-abs diff + residual classification, per the shell-matrix
method).

Verify: the capture manifest pins candidate SHA, OS, viewport, DPR,
theme and isolated snapshot/PTY identity; every mode row has both-leg
captures and a recorded diff verdict.

### C6 — Focus / lifecycle / appearance / DPI contract

- `App::close_requested` default-allow = Electron parity (no quit
  confirm); all close paths (caption, menu, OS) converge on it.
- `Appearance::System` + `ThemeChanged` → `sync_title_bar` re-tint /
  traffic-light re-place (Electron `syncWindowChrome` analogue).
- Focus/blur: cpui does not expose focus events to `App`. **Recorded
  disposition**: no L1a contract requires focus-reactive window UI
  (terminal wake/IMD re-place is framework-internal; product focus
  semantics live in L1c's `FocusTarget` producer). If the reviewer
  finds a contract needing it, this becomes an `open` row — not a
  silent pass.
- DPI/scale: logical-px layout + `Ui::scale_factor()`; positive
  `window.scale` startup mark asserted on both OS legs (macOS Retina
  2.0; Windows `windows-native.yml` smoke).
- Single-window scope recorded; reveal-timing/menu-autohide divergences
  from `window.md` §3 remain recorded divergences with basis (no async
  page load; menu now exists per C4 so only `autoHideMenuBar`
  equivalence is moot on Windows — Alt opens the native menu).

Verify: `window.md` rows cross-checked; smoke evidence JSONs carry
`window.scale`; divergence rows each name their basis.

### C7 — Evidence integrity and enforcement

Every artifact above is committed at the candidate SHA with provenance
(git SHA, OS, viewport, DPR, theme, build), the layer-gates L1a ledger
rows are re-graded consistently with `layer-state.json`, and all gates
run from the trusted base (`scripts/ci.sh`, `cpui-scope.yml`).

Verify: `bun scripts/check2/layer-gates.ts`,
`bun scripts/scope/check-cpui.ts <trusted-base> <head>` PASS on the
transition PR; evidence files hash-match the record.

## Explicitly out of L1a scope

- Content layout / split / scroll / panel dock geometry — L1b (#1015,
  strict order: L1a must be accepted first).
- Font/token/pointer/IME/clipboard rendering-input contracts — L1c
  (#1016).
- Terminal attach/render/input — L1d (#938).
- Packaging, install, switch, release candidate — #1007/#1115/#1081;
  real-machine daily-use acceptance — #1117.
- App-level appearance modes beyond `Appearance::System` — recorded
  `open` row owned by L1c/L5 (`window.md` §4).

## Record proposal checklist (for the independent reviewer)

Before installing `L1a: partial -> accepted`:

- [ ] C1–C7 each verified against the candidate SHA with the commands
      above; results recorded with SHA + date.
- [ ] Any criterion found failing gets an exact ticket (reproduction +
      fix scope) rather than a state rewrite; L1a stays `partial` until
      the ticket lands and the criterion re-verifies.
- [ ] Recorded divergences (C6) each carry their basis; no `open` row
      remains un-dispositioned.
- [ ] `contract` = this file's blob SHA at the trusted base;
      `evidence` = the hashed artifacts the reviewer actually
      consulted; `review.reviewer` names the independent reviewer;
      `review.pr` = the record-install PR.
