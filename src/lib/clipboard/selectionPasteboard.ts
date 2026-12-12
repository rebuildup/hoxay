/*
 * App-global selection clipboard (issue #1275) — the hoxay equivalent of
 * Ghostty's named selection pasteboard (`com.mitchellh.ghostty.selection`,
 * `NSPasteboard+Extension.swift`).
 *
 * Semantics mirrored from Ghostty 1.4 (`src/Surface.zig`):
 * - the slot is app-global: a selection written by any pane — local or
 *   remote — can be pasted into any other pane, like the shared named
 *   pasteboard;
 * - it is fed ONLY by OSC 52 writes targeting the `selection` clipboard
 *   (and `primary` where a platform has one — hoxay's targets do not, so
 *   primary writes are dropped like the macOS apprt's nil pasteboard).
 *   It is NOT fed by the live surface selection or by copy-on-select:
 *   Ghostty's `copy-on-select` compat maps `true` to `clipboard`
 *   (standard only) off Linux, so ordinary selection commits never
 *   touch this slot;
 * - it persists until overwritten: clearing a selection does not clear
 *   the slot, matching the pasteboard retaining its last write;
 * - readers are the `paste_from_selection` chord (super+shift+v on macOS,
 *   shift+insert elsewhere) and middle-click `primary-paste` — both
 *   surface as the core's `selection_paste` effect.
 */

let slot: string | null = null;

/** Current selection-clipboard text, or null when never written. */
export function getSelectionClipboard(): string | null {
  return slot;
}

/** Record an OSC 52 `selection` clipboard write (decoded text). */
export function setSelectionClipboard(text: string): void {
  slot = text;
}
