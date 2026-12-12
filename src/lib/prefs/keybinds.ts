/*
 * App-level keyboard shortcut registry (issue #1287) — the single
 * source the help overlay (`src/shell/overlays/HelpOverlay.tsx`)
 * renders. Only chords that actually exist in the shell are listed;
 * palette commands without a chord stay discoverable through ⌘K
 * itself, and terminal-encoder chords (scroll/selection) live in the
 * surface core, not here.
 *
 * `mod` follows `modKey`: Meta on macOS, Ctrl elsewhere. The command
 * palette is the exception — `App.tsx` accepts Meta **or** Ctrl on
 * every platform, so its label shows the platform-primary chord.
 */

import { isMacPlatform } from "./shortcuts.ts";

export type KeybindGroup = "General" | "Navigation" | "Panes";

export interface KeybindEntry {
  id: string;
  group: KeybindGroup;
  /** Action description shown left of the chord. */
  label: string;
  /** Platform-resolved chord label ("⌘K", "Ctrl+Alt+B", "/"). */
  chord: string;
  /** Extra match terms for the overlay's filter. */
  keywords: string;
}

function modChord(key: string): string {
  return isMacPlatform() ? `⌘${key}` : `Ctrl+${key}`;
}

function modAltChord(key: string): string {
  return isMacPlatform() ? `⌥⌘${key}` : `Ctrl+Alt+${key}`;
}

const GROUP_ORDER: KeybindGroup[] = ["General", "Navigation", "Panes"];

/**
 * Effective app chords for the current platform. Entries that only
 * exist on one OS (the ⌘B sidebar binding) are omitted elsewhere —
 * same rule as `sidebar_hint()` in the GPUI shortcuts port.
 */
export function keybindEntries(): KeybindEntry[] {
  const mac = isMacPlatform();
  const entries: KeybindEntry[] = [
    {
      id: "palette",
      group: "General",
      label: "Command palette",
      chord: modChord("K"),
      keywords: "commands search actions",
    },
    {
      id: "help",
      group: "General",
      label: "Keyboard shortcuts",
      chord: modChord("/"),
      keywords: "help keys shortcuts overlay",
    },
    {
      id: "right-panel",
      group: "General",
      label: "Toggle right panel",
      chord: modAltChord("B"),
      keywords: "panel plugins dock",
    },
    {
      id: "settings-search",
      group: "General",
      label: "Search settings",
      chord: "/",
      keywords: "settings find",
    },
    {
      id: "goto",
      group: "Navigation",
      label: "Go to workspace, tab or pane",
      chord: modChord("K"),
      keywords: "jump navigate finder",
    },
    {
      id: "pane-focus",
      group: "Panes",
      label: "Focus pane in a direction",
      chord: mac ? "⌘← ⌘→ ⌘↑ ⌘↓" : "Ctrl+Alt+← Ctrl+Alt+→ Ctrl+Alt+↑ Ctrl+Alt+↓",
      keywords: "arrow focus move pane direction",
    },
    {
      id: "pane-find",
      group: "Panes",
      label: "Find in pane",
      chord: mac ? "⌘F" : "Ctrl+Shift+F",
      keywords: "search find text",
    },
  ];
  if (mac) {
    entries.push({
      id: "sidebar",
      group: "General",
      label: "Toggle sidebar",
      chord: "⌘B",
      keywords: "sidebar navigation",
    });
  }
  return entries;
}

export function keybindGroups(): { name: KeybindGroup; items: KeybindEntry[] }[] {
  const entries = keybindEntries();
  return GROUP_ORDER.map((name) => ({
    name,
    items: entries.filter((e) => e.group === name),
  })).filter((g) => g.items.length > 0);
}
