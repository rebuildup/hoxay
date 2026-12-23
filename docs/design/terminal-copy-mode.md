# Copy mode — shared semantic contract (#1265)

Canonical reference: herdr `src/client/shell/copy_mode.rs` +
`src/copy_mode.rs` + `src/pane/terminal.rs` (`RetainedTextBuffer`,
`word_motion_target`, `paragraph_motion_target`, `search_text_window`,
`extract_selection`) at herdrdev/herdr `e8d7d9705a7a2c89cef4dd42079379f05685af87`
(local checkout `/Users/rebui/work/herdr`, used for the #1265 semantic
port and its independent reviews). This document is the
single semantic spec every leg (Electron TS, ui-cpui, herdr-ui) ports;
legs must not diverge silently — differences are recorded in the parity
ledger.

## Implementations

- **Electron (TS)**: `web/src/lib/model/scrollbackMode.ts` — pure model over
  `CopyModeEnv` (`textRows`/`textOf` from `GhosttyEngine`) plus
  `CopyModeHost`, the per-surface controller mirroring Rust
  `ScrollbackMode` (mode state + tracked-row anchors + event/snapshot
  types). Host wiring in `web/src/components/pane/terminal.tsx`; the same
  host drives `SurfaceCore::{enter,exit}_scrollback_mode`,
  `scrollback_key`/`scrollback_frame`/`scrollback_snapshot` for the
  differential harness. Tests: `web/src/lib/model/scrollbackMode.test.ts`
  (incl. real libghostty-vt tracked-ref regressions).
- **Differential coverage**: `quality/harness/scenarios/terminal/surface/scrollback-mode.json`
  drives `surface_scrollback_{enter,key,frame,snapshot,active,exit}`
  through both `SurfaceCore` ports on the real engine — entry/selection
  clearing, all motion families, search + `n`/`N` direction pinning,
  charwise/linewise yank text, write-invalidation via `scrollback_frame`,
  and exit offset restore are asserted byte-identical across legs.
- **Rust legs (ui-cpui, herdr-ui)**: `crates/terminal-surface/src/scrollback_mode.rs`
  — the same state machine ported over `CopyModeEnv` backed by
  `terminal-core::GhosttySession::text_rows`/`text_of` (absolute kept-row
  coordinates identical to the TS leg). Tests: the `scrollback_mode::tests`
  module in the same file mirror the TS contract cases. Engine cell
  provider: `GhosttySession::text_rows` in `crates/terminal-core`.
  Host wiring: `SurfaceCore::enter/exit_scrollback_mode` +
  `scrollback_key`/`scrollback_frame`/`scrollback_snapshot`;
  `ScrollbackOverlay` paint + cursor suppression in
  `crates/terminal-render`. Single-owner handoff: ui-cpui exits sibling
  mounts on entry; herdr-ui shares a `ScrollbackOwner`
  (`WeakEntity` registry) across `TerminalView`s — covered by
  `tests/pane/terminal.rs::scrollback_mode_single_owner_handoff`.
- Known editor-local approximations (both legs, recorded not hidden):
  search-prompt editing covers printable chars + Backspace/Delete/
  arrows/Home/End — no kill-ring, IME composition, or paste; the prompt
  cursor index is a char index (Rust) / UTF-16 index (TS) and never
  leaves the prompt text.
- Ctrl page chords (`ctrl+b/f/u/d`) fire only when ctrl is held without
  alt/meta. herdr's match arm uses `modifiers.contains(CONTROL)`, which
  also fires with alt/meta held — a deliberate tightening, applied
  identically by all three legs (the modal contract still swallows the
  key either way).

## Coordinate space

- Rows are absolute kept-text rows: `0` = oldest retained row,
  `max_offset_from_bottom + viewport_rows - 1` = bottom of the live
  screen. `max_offset_from_bottom` = rows kept above the screen
  (engine `history().scrollback`).
- Cols are terminal cell columns `0..cols-1`. Wide glyphs occupy two
  cells (head + spacer tail); spacer heads/tails never start atoms.
- Viewport is `offset_from_bottom` ∈ `[0, max_offset_from_bottom]`;
  `viewport_top = max_offset_from_bottom - offset_from_bottom` is the
  first visible kept row. Engine `scrollFromBottom(offset)` is the
  direct equivalent.

## Entry (`enter_copy_mode`)

- Target is the focused pane only (hoxay: whichever pane surface holds
  keyboard focus — see "Pane eligibility"; copy mode is client-local
  and needs no operator promotion or PTY input).
- Cursor initial position:
  - If the pane's terminal cursor is visible inside the pane rect:
    `(viewport_top + cursor.y - inner.y, cursor.x - inner.x)`.
  - Else: `(viewport_top + inner_height - 1, col 0)` — bottom row of the
    *viewport*, column 0. NOT the history bottom-right.
- Captures at entry: `content_revision`, `geometry (w, h)`,
  `alternate_screen_active`, `offset_from_bottom`,
  `max_offset_from_bottom`, `entry_offset_from_bottom`.
- Entering while another pane's copy mode is active exits the old one
  first (restoring its entry offset).
- Entry chord is the canonical registry action `pane.scrollback_mode`
  (`shared/keybinds.json`, context `pane`): ⌘⇧B on macOS,
  Ctrl+Shift+B elsewhere. Every leg resolves it through the registry —
  never a hand-rolled predicate — so dispatch and help rows cannot
  diverge.

## Key routing

- Search prompt captures every key before mode commands: `Esc` closes
  the prompt only, `Enter` submits. Electron implements a bounded
  TextEditor subset — char insert at cursor, ←/→/Home/End cursor motion,
  Backspace/Delete — over UTF-16 indices; ctrl chords, kill-ring, word
  motion, and `insert(text)` (IME/paste) remain leg-level gaps recorded
  here rather than silently diverging. Rust legs should reuse their
  existing line-editor primitive where one exists.
- `Esc`: if selection or any search state is dirty → clear it
  (selection, query, direction, matches, `search_generation++`,
  `copy_after_search=false`); else exit without copy.
- `Enter`/`y`: if a search operation is still in flight, defer the copy
  (`copy_after_search`) until the result lands; else exit with copy.
- `q`: exit without copy.
- Movement keys: ←/→/↑/↓ = ±1 cell (col/row), `PageUp`/`PageDown` =
  page scroll, `Home`/`0` = col 0, `End`/`$` = LineEnd motion.
- Ctrl chords: `ctrl+b`/`ctrl+f` = full page, `ctrl+u`/`ctrl+d` = half
  page.
- Command chars (shift resolved, no ctrl/alt/meta): `v`/space char
  selection, `V` line selection, `h j k l`, `g`/`G` history extremes,
  `0 $ ^`, `/ ?` search, `n N` repeat, `w b e W B E { }` motions.
- Unrecognized keys are ignored (modal contract — nothing reaches the
  pane).

## Movement semantics

- `move_copy_cursor`: col clamps `[0, w-1]`; row clamps
  `[0, max_offset + h - 1]`; then `reveal` scrolls only when the cursor
  leaves the viewport (search-result reveals reserve one extra row for
  the mode bar).
- `move_copy_page(dir, half)`: `lines = h<=2 ? 1 : half ? h/2 : h-2`.
  BOTH cursor.row (±lines, clamped) and `offset_from_bottom` (∓lines,
  clamped) move — the cursor keeps its viewport position while the text
  pages.
- `g`/`G`: cursor to row 0 / last row AND offset to max / 0 — full
  viewport jump, not minimal reveal.
- Motions are computed over the retained text buffer (below); the
  server returns a target cursor and a fresh `content_revision`.

## Text buffer (`RetainedTextBuffer`)

- Built from screen text rows: per-cell grapheme clusters with wide /
  spacer-head / spacer-tail flags; `soft_wrapped` joins continuation
  rows into one logical line (words and matches CAN span soft wraps);
  a non-wrapped row end emits a whitespace atom (line boundary).
- `text_class`: first char whitespace → Whitespace; ASCII in
  `COPY_MODE_WORD_SEPARATORS` → Separator; else Word. Word motions
  treat each *class run* as a word (punctuation is its own run — `w`
  lands on `-` in `foo-bar`); big-word motions split only on
  whitespace.
- Word motion algorithms operate on the atom list exactly as
  `RetainedTextBuffer::word_motion` (`next/previous_word_start`,
  `next_word_end`, big variants); targets are atom start points.
- Windowed: motions scan a 64-row window around the cursor, doubling
  until the target is interior or the buffer edge is reached.
- Paragraph motion: scan ≤1000 rows for a *blank* row (all cells
  whitespace); target = `{row: candidate, col: 0}` — column is NOT
  preserved.
- `LineEnd` = column of the last non-space cell (cell-width aware);
  `FirstNonBlank` = column of the first non-whitespace cell.

## Search

- Smart-case: any uppercase char in the query → case sensitive,
  otherwise case-insensitive (Unicode-aware both sides).
- Matches are regex-escaped substrings over logical lines (soft-wrap
  joined, each line's trailing blanks trimmed); a match's start/end map
  back to cell points through per-cell spans.
- Forward origin = cursor (or previous match's `end` on repeat);
  target = first match with `start > origin`, wrapping to the first
  match when none. Backward origin = cursor (or previous `start`);
  target = last match with `end < origin`, wrapping to the last.
- Result carries `total` (all matches), a ≤1024-match window centered
  on the target, `current` (index within window), `current_global`.
- Repeat (`n`/`N`) re-issues with `previous` = current match; `N`
  reverses direction *for that repeat only* — the stored
  `search_direction` stays pinned to the last submitted search, so
  repeated `N` keeps walking backward (herdr `apply_copy_search_result`
  only writes `search_direction` when `!repeat`). Empty query → no-op.
- Applying a result sets cursor = match start, reveals (mode-bar
  reserve), syncs selection, stores query/direction/matches.

## Selection and yank

- `v`/space → character selection anchored at cursor; `V` → linewise
  anchored at cursor row (full width `w-1` on every row).
- Every cursor move re-syncs the selection range (anchor↔cursor;
  linewise anchor_row..cursor.row).
- Exit with copy: a live explicit selection wins; when there is NO
  selection, the *current search match* becomes the copied range.
- Copied text comes from the engine's canonical selection formatter
  (`textOf`/extract_selection equivalent: soft-wrap joined, trailing
  blanks trimmed, rows joined by newline) — never hand-joined row text.
- Clipboard write failures must surface through the existing clipboard
  contract, not be silently treated as success.

## Exit

- Restores `entry_offset_from_bottom` — NOT scroll-to-bottom.
- Mode returns to Terminal; selection, search state and the operation
  pipeline are reset.

## History identity contract (tracked grid refs)

herdr keys copy-mode state to the server's `content_revision`, which bumps
on every history mutation. Local engines expose no generation counter, so
each leg pins every row the copy state references — cursor, selection
anchor, each search-match endpoint — with the engine's **tracked grid
reference** (`ghostty_terminal_grid_ref_track` /
`ghostty_tracked_grid_ref_point|set|free`; TS `GhosttyEngine.trackRow`/
`trackedRowY`/`setTrackedRow`/`freeTrackedRow`, Rust
`GhosttySession::track_row`/`tracked_row_y`/`set_tracked_row`/
`free_tracked_row`) and reconciles on every key AND on every non-key
output/wheel/resize frame *before* the next key is handled:

- A tracked ref addresses a physical kept row: it resolves to the row's
  *current* kept-row y across scrollback growth and top-prune, and
  reports no value once the row is discarded (scrollback clear, prune
  past it, reflow, reset, alt-screen swap).
- On reconcile the leg MUST rewrite each state row through its pin —
  a deterministic remap, never a guess — and drop exactly the component
  whose row is gone: cursor row → clamp into the kept range; selection
  anchor → drop the selection; any search-match endpoint → drop the
  whole submitted search (n/N and the yank fallback go with it).
- Coordinate-space changes (cols, rows, alt-screen) are NOT row-identity
  questions: the leg MUST explicitly invalidate selection and search and
  clamp the cursor (`invalidateCopyState`) and release all pins.
- Scroll position (`offset_from_bottom`) and `max_offset` are refreshed
  from the engine on every reconcile; scrolling alone never changes
  identity.
- There is no sampled fingerprint: identity comes from the engine's own
  row tracking, so "same counts, different text" cases (clear+rewrite,
  RIS reset+replay) cannot produce a wrong copy — the pins simply report
  the rows as gone.

Regression evidence: `web/src/lib/model/scrollbackMode.test.ts` "row
identity (real engine)" runs tracked refs against the real
libghostty-vt wasm for growth stability, scrollback-clear discard, RIS
reset, and `CopyModeHost` remap/drop end-to-end;
`crates/terminal-surface/src/scrollback_mode.rs` covers the same
contract with a fake pin table plus a live `GhosttySession` host test.

## Pane eligibility

Copy mode is client-local and never sends input, so it is available on
both writable and observe panes. UI focus and server operator/attach
ownership are separate axes: an observe pane's local engine still holds
its own kept scrollback for read, while `pane.scroll` remains an
observe-safe RPC for viewport moves outside copy mode. The practical
history bound is whatever the leg engine retains (`scrollbackLines` /
byte caps), identical for both pane kinds — observe is not a reduced
scope.

## Display contract

- The copy cursor is an overlay cell; while copy mode is active the live
  engine cursor is suppressed (`setCursorSuppressed`) so exactly one
  cursor is visible — the copy cursor.
- Search results render every window match dimmed with the current match
  highlighted, and the status shows `current_global+1/total` (the global
  match index, not the window-local one) when a submitted search has
  matches.
- Non-key updates (attach output, wheel, resize) reconcile copy state
  and repaint the overlay before the next key — the overlay never shows
  a stale cursor/selection/search state.

## Clipboard contract

Yank writes through the same serialized clipboard path as copy-on-select
(`createSelectionCopy` with the setting bypassed): writes are ordered,
failures are never reported as success, and an empty selection writes
nothing.
