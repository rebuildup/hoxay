# GPUI state-matched captures — #809 leg 2

Program #801. Second capture leg: the real `herdr-ui` window driven
through arbitrary states via the `HOXAY_UI_RPC` JSON-lines transport
(`crates/herdr-ui/src/core/ui_rpc.rs`), captured by
`scripts/gpui/capture-states.ts`. This removes the leg-1 blocker
("GPUI state transport — fixture-initial only").

## Method

- Same isolated session fixture as `capture-gpui.sh` /
  `capture-evidence.ts` (two workspaces, scrollback-rich panes,
  `ht3gpui` session).
- `HOXAY_UI_RPC=1` enables a stdin JSON-lines channel; every verb
  dispatches through `WindowHandle::update` on the UI thread — the
  same handlers user input reaches (`select_workspace`,
  `toggle_palette`, `open_settings_section`, `bridge_rpc` pane ops,
  `set_appearance` + `persist_save`, `open_*_context_menu`,
  `right_panel.open_surface`/`set_open`, `NoticeStore::push`/dismiss,
  `Window::resize`).
- Context menus have no pointer in the transport, so
  `contextmenu.open {kind}` picks the real open handler and anchors
  the popover at a fixed point inside that surface's region — menu
  contents are identical to a right-click; only the position is
  approximated.
- Each state: act/observe steps → settle → `screencapture` of the
  window → `NN-name.png` + `manifest.json` (every RPC reply recorded;
  gitignored PNGs, committed manifest).

## Coverage (28 captured states, zero skips)

shell-default, workspace select (b→a), sidebar collapse/restore,
command palette open/close, goto picker open/close, settings
general/appearance open + close, pane split-right, pane zoom
on/off, theme light/dark/system, context menus
(workspace/pane/closed), right panel plugins open/closed, notice
toast push/clear, narrow viewport (680x800 — GPUI's 640px
`window_min_size` floors below Electron's 480 leg, still under the
768/980 breakpoints), window restore, right-panel usage surface
(paired with the Electron leg's live Usage panel — the GPUI body is
the honest #806 placeholder pending #716).

Identical-md5 groups are the honest return-to-baseline states:

- `03==05==07==09==12` — workspace/sidebar/palette/goto/settings
  close all resolve to the same dark workspace-a frame.
- `13==15==17==18==21` — split-right is the post-split baseline;
  unzoom, dark theme, system theme (resolves dark here) and
  context-menu close all land on it.
- `25==27` — notices cleared and window restored share the
  post-panel baseline.

Recorded pixel deltas (all verified, none are state defects):

- `23-right-panel-closed` vs `21` — terminal selection-wash pixels
  (`terminal_selection_background`) repaint at a different anchor
  after the panel focus round-trip; the panel column itself is fully
  closed and `state.panel_open` observed `false`.
- `25`/`27` vs `21` — ~800 px confined to the tabstrip region
  (x600–800, y0–100): live agent-status/tab-label text updated by a
  bridge poll during the run. Real data flow, not a layout change.
- `01`/`02` vs the `03` group — startup/first-select frames settle
  at slightly different paint phases (attach cursor, scroll
  position); subsequent selects are pixel-stable.

## Pairing

Electron legs for the same states come from
`scripts/evidence/capture.ts` (headless Chrome CDP); diff/visual
review per `docs/design/conformance/verification.md` Pass A/B is the #809
triage step that consumes these PNGs. Known leg differences:
Electron narrow is 480x800 mobile-sheet; GPUI floors at 640px
min-size so the narrow leg is 680x800 (same sub-768/980 layout
modes, no mobile sheet chrome — GPUI has no sheet-sidebar port).

## Run manifests

Per-run capture logs from later #809 comparison rounds are kept beside
this leg's manifest (the per-round `gpui-states-rN/` directories were
collapsed into this directory to satisfy the single-child-directory
guard rule; PNGs remain gitignored):

- `r9.manifest.json` — r9 run, 29 states, zero skips (referenced by
  `809-compare-r9`/`r10` READMEs).
- `r10.manifest.json` — r10 run extended through r13, 31 states, zero
  skips (referenced by `809-compare-r11`/`r12`/`r13` READMEs).
