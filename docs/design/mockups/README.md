# hoxay shell mockup

[`hoxay-shell.pen`](hoxay-shell.pen) is the editable Git source for this mockup. The [manifest and lossless WebP images](../evidence/1303/) are derived review artifacts, not screenshots of a running product. The `Components` and `Panels` pages are editable libraries, not standalone product states. Host-local sample labels were replaced with demo values for publication.

## Review images

| State | WebP | What to inspect |
| --- | --- | --- |
| 01 · Workspace view — dark | [rQn7x](../evidence/1303/rQn7x.webp) | Workspace selection, tab hierarchy, split panes, status shelf |
| 02 · Right panel docked — dark | [oEOh5](../evidence/1303/oEOh5.webp) | Dock boundary, panel tabs, remaining terminal area |
| 03 · Multi-machine, zoomed pane — light | [u67fpV](../evidence/1303/u67fpV.webp) | Machine grouping, zoom affordance, light contrast |
| 04 · Settings — routed overlay | [TPVUE](../evidence/1303/TPVUE.webp) | Settings navigation and overlay hierarchy |
| 05 · Command menu (⌘K) — dark | [nuoTs](../evidence/1303/nuoTs.webp) | Search priority, command grouping, shortcut legibility |
| 06 · Machine offline — dark | [kFTd7](../evidence/1303/kFTd7.webp) | Offline indication and recovery affordance |
| 07 · Windows 11 — windowed, right panel docked | [B1BIYI](../evidence/1303/window-modes/B1BIYI.webp) | Window controls and panel alignment |
| 08 · Windows 11 — maximized | [IvaOi](../evidence/1303/window-modes/IvaOi.webp) | Maximized chrome and usable pane area |
| 09 · Windows 11 — fullscreen | [Po1RF](../evidence/1303/window-modes/Po1RF.webp) | Fullscreen chrome and pane bounds |
| 10 · macOS — fullscreen, header on hover | [rN8DH](../evidence/1303/window-modes/rN8DH.webp) | Revealed header and overlap with content |
| 11 · Sidebar collapsed, thread details — dark | [aP21x](../evidence/1303/aP21x.webp) | Remaining navigation and details dock |
| Source Control · Clean | [JoPwB](../evidence/1303/JoPwB.webp) | Empty-state copy, change count and commit affordance |

## Hover and context-menu states

`Shell · Hover & Context Overlays` on `Components` contains the menu and hover-card masters. Secondary click or the context-menu key opens an action menu; hover or keyboard focus reveals information. The six additional `Pages` frames show these states separately, not simultaneous overlays.

| State | WebP | What to inspect |
| --- | --- | --- |
| Workspace row · Context menu | [nhwoS](../evidence/1303/overlays/nhwoS.webp) | Row anchor, rename highlight, ID copy, destructive close |
| Device row · Context menu | [hNwFL](../evidence/1303/overlays/hNwFL.webp) | Light-theme contrast and machine-scoped actions |
| Terminal tab · Context menu | [d8olD](../evidence/1303/overlays/d8olD.webp) | Disabled focus and move-left actions on the first selected tab |
| Terminal pane · Context menu | [CyyNH](../evidence/1303/overlays/CyyNH.webp) | Pane-local split, zoom, details, copy, and close |
| Agent row · Hover details | [FO9PY](../evidence/1303/overlays/FO9PY.webp) | Read-only details beside the originating agent row |
| Device add · Hover tooltip | [hg349](../evidence/1303/overlays/hg349.webp) | Device-specific label under the add control |

## Re-export and evaluate

Open the `.pen` file in Pen. Export each of the 18 frames listed in the [manifest](../evidence/1303/manifest.json) individually as PNG at 1×, using the frame ID as the filename. Convert each PNG with `cwebp -lossless input.png -o output.webp`, using the manifest's relative output paths. Keep PNGs local and commit the updated WebPs and manifest with any change that affects the renders.

Review each frame at 1× against the matching Pen component master/variant — the mapping of frame and node IDs to implementation owners and acceptance cases is [`docs/design/cpui/pen-canonical.md`](../cpui/pen-canonical.md) (ADR-0043). For shell behavior and uncovered states, the Electron-derived semantic contract in the [shell inventory](../cpui/shell-inventory.md) and `docs/design/ux/` remains the reference, rendered in this document's visual grammar; T3 Code is the reference for states Pen does not define. Match platform, window size, theme (`mode` dark/light), and fixture state where applicable. Record the frame ID, Pen commit, compared candidate SHA(s), expected vs. observed discrepancy, and verdict (`pass`, `deviation`, or `not checked`) in the review PR. A mismatch against the applicable Pen node/variant is a FAIL; an intentional Electron-appearance difference that Pen supersedes is not. The initial `JoPwB` export shows a `100` change count and prominent commit action next to `No changes`; verify both against the clean-state contract rather than treating the image as the expected result.

Use [conformance verification](../conformance/verification.md) for implementation evidence, including captures from an isolated herdr test session. Static frames cannot verify interaction, native window behavior, terminal I/O, or CPUI equivalence; this record does not change migration acceptance or authorize plugin work.
