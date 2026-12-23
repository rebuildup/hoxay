# RC 0.10.3 native-terminal comparison evidence

RC head: `a2c97c909` (release-0-10-3, includes #1647 version bump, #1648 IME
anchor, #1649 focus-intent rollback/causality, #1650 OSC52/BEL plumbing).

Environment: macOS arm64, `hoxay-cpui` debug build, isolated herdr session
`hoxrc0103` (socket `~/.config/herdr/sessions/hoxrc0103/herdr.sock`,
state `/tmp/hoxrc0103-state`). Drive harness: `scripts/capture/drive.swift`
(AXUIElement raise + `screencapture -l<winid>` + phased continuous
CGScrollWheel events — plain `scrollWheelEvent2` posts are dropped by winit).

## Legs

- **wheel scroll**: phased continuous scroll events move
  `pane.scroll.offset_from_bottom` (92→61→178 observed); `pane.scroll` RPC
  reads back consistent offsets; `max_offset_from_bottom` 1957,
  `viewport_rows` 46.
- **clipboard write (OSC52-adjacent)**: sentinel lines echoed via `cat`;
  `pbpaste` round-trip verified at scroll offset ≈ 0.
- **selection at bottom (offset ≈ 0–2)**: drag-select + `cmd+c` copies seq
  lines to pasteboard — PASS.
- **selection while host-scrolled (offset ≥ 35)**: no selection highlight
  rendered (window-capture pixel diff), `cmd+c` leaves clipboard unchanged,
  `⌘⇧B` scrollback copy mode also fails. → filed as **#1652** (P0 residual,
  #1634/#1636 contract).
- **IME real-OS leg**: **PASS** — full chain `ime enabled` → `preedit`
  逐次成長 → `commit "こんにちは"` → pane pty 到達. Initial FAIL was a
  harness artifact: the verify script's `CFBundleIdentifier` was renamed
  (`cpui-ime-verify` → `cpui_ime_verify`), losing the per-app Kotoeri
  input-source memory; macOS per-app input sources are keyed by bundle id
  and `TISSelectInputSource` only affects the calling process. Verified by
  re-running with the original bundle id. Evidence: `ime-pass/`; issue
  #1653 closed as not-a-product-defect. Harness fragility tracked for a
  follow-up fix.
- **OSC52/BEL delivery**: decode→bridge→renderer plumbing merged (#1650) but
  end-to-end delivery remains gated on upstream herdrdev/herdr#6381 —
  documented as upstream-blocked, not an hoxay defect.

## Files

- `03_scrolled.png`, `04_dragheld_scrolled.png`, `05_before_drag.png`,
  `06_during_drag.png` — scroll/selection captures
- `ime/` — IME leg logs (`ime-events.log`, `pane-*.txt`)
