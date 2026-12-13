# Copy mode — shared semantic contract (#1265)

Canonical reference: herdr `src/client/shell/copy_mode.rs` +
`src/copy_mode.rs` + `src/pane/terminal.rs` (`RetainedTextBuffer`,
`word_motion_target`, `paragraph_motion_target`, `search_text_window`,
`extract_selection`) at the pinned audit revision. This document is the
single semantic spec every leg (Electron TS, ui-cpui, herdr-ui) ports;
legs must not diverge silently — differences are recorded in the parity
ledger.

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

- Target is the focused pane only (hoxay: the writable/focused attach —
  observe panes are never focused, so the contract is preserved without
  an extra capability; copy mode itself is client-local and needs no
  operator promotion or PTY input).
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

## Key routing

- Search prompt captures every key before mode commands: `Esc` closes
  the prompt only, `Enter` submits, everything else goes to the prompt
  editor (`TextEditor`: grapheme cursor, ←/→/ctrl-b/f, Home/End/ctrl-a/e,
  alt-b/f word motion, Backspace/Delete/ctrl-d/u/k/w/y kill-ring,
  printable insert; `insert(text)` is the IME/paste path and normalizes
  control chars to spaces).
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
  reverses direction. Empty query → no-op.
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

## Local-generation contract (replaces `content_revision`)

- Each leg engine exposes a text identity: kept-row count, scrollback
  depth, cols, rows, plus a prune delta.
- Top-prune (scrollback shrinks, geometry unchanged): remap cursor,
  selection anchors, search matches and viewport by the pruned delta —
  the same text stays addressable.
- Reflow (cols/rows change) or un-mappable identity change: explicitly
  invalidate selection and search matches (never copy stale text);
  cursor clamps into range.
- `alternate_screen_active` is captured for parity bookkeeping; motion
  and search semantics are unchanged.
