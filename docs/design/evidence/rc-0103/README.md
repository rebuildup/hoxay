# RC 0.10.3 native-terminal evidence

Release candidate head: `2a2deffb2` (`release-0-10-3`, CI green).
Earlier legs were captured on `a2c97c909`; the post-#1652-fix selection leg
was verified on fix commit `50c3ef2ba` (merged as `2a2deffb2` via PR #1658).

Environment: macOS arm64, `hoxay-cpui` debug build, isolated herdr sessions
(`hoxrc0103`, `hoxrc1652`; sockets under `~/.config/herdr/sessions/`).
Drive harness: `scripts/capture/drive.swift` (AXUIElement raise +
`screencapture -l<winid>` + phased continuous CGScrollWheel events — plain
`scrollWheelEvent2` posts are dropped by winit).

Scope note: these legs verify hoxay self-consistency (host scroll offsets,
selection/clipboard round-trips, IME commit reaching the pty). A side-by-side
visual comparison against Ghostty/Alacritty/Zed/herdr TUI was **not**
performed and is recorded as an open gap, not a PASS.

## Legs

- **wheel scroll** (`a2c97c909`): phased continuous scroll events move
  `pane.scroll.offset_from_bottom` (92→61→178 observed); `pane.scroll` RPC
  reads back consistent offsets; `max_offset_from_bottom` 1957,
  `viewport_rows` 46.
- **clipboard write at bottom** (`a2c97c909`): sentinel lines echoed via
  `cat`; `pbpaste` round-trip verified at scroll offset ≈ 0.
- **selection at bottom** (`a2c97c909`): drag-select + `cmd+c` copies seq
  lines to pasteboard — PASS.
- **selection while host-scrolled**:
  - `a2c97c909`: FAIL — no selection highlight, `cmd+c` unchanged,
    `⌘⇧B` copy mode also failed at offset ≥ 35 → filed **#1652** (P0).
  - `50c3ef2ba` (post-fix, session `hoxrc1652`, `offset_from_bottom=4226`):
    drag + ⌘C copied the actual scrollback lines (`745`, `746`, …) —
    previously the clipboard stayed unchanged. Recorded output:
    PR #1658 body, "Verified live". Root cause and fix:
    `projected_viewport_top()` clamp in `terminal-surface`/`terminal-render`.
  - Residual: copy-mode (⌘⇧B) anchors/yanks the visible viewport but cannot
    scroll into scrollback (engine holds none; herdr owns paging) — **#1659**.
- **IME real-OS leg** (`a2c97c909`): **PASS** — full chain `ime enabled` →
  `preedit` 逐次成長 → `commit "こんにちは"` → pane pty 到達. The initial
  FAIL was a harness artifact: the verify script's `CFBundleIdentifier` was
  renamed (`cpui-ime-verify` → `cpui_ime_verify`), losing the per-app
  Kotoeri input-source memory; macOS per-app input sources are keyed by
  bundle id and `TISSelectInputSource` only affects the calling process.
  Evidence: `ime-pass/`; issue #1653 closed as not-a-product-defect; the
  script now fails fast with the real cause (#1654, merged via #1657).
- **OSC52/BEL delivery**: decode→bridge→renderer plumbing merged (#1650) but
  end-to-end delivery remains gated on upstream herdrdev/herdr#6381 —
  **upstream-blocked, not an hoxay defect**; no PASS claimed.

## Not measured (explicit gaps)

- Side-by-side native terminal visual/behavioral comparison (Ghostty,
  Alacritty, Zed, herdr TUI).
- Windows/uuu leg — all captures are macOS arm64 only.
- OSC52/BEL real delivery (upstream-blocked, above).
- Copy-mode scrollback paging (#1659, known limitation).

## Files

- `0*.webp` — window captures (webp; PNG is gitignored by policy).
  `01`/`02` are the pre-fix FAIL state, `03`–`06` the scroll/drag sequence.
- `ime/` — first IME attempt logs (commit→pty FAIL, harness artifact).
- `ime-run2/`, `ime-run3/` — intermediate IME runs during root-causing.
- `ime-pass/` — passing IME run (`events.log` shows
  `ime enabled` → `preedit` → `commit "こんにちは"`; `pane-final.txt`
  shows the pty echo).
