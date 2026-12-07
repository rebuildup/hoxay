/**
 * "The program in this pane is waiting for a keypress" detection
 * (issue #651).
 *
 * Full-screen apps print their startup warnings and input-wait prompts on
 * the terminal screen itself — Vim/Neovim's hit-enter prompt after a failed
 * DSR query ("E1568 … Press ENTER or type command to continue"), less/git
 * pager's "--More--", and friends. On the attach path the server blits the
 * visible screen as plain ANSI (no alternate-screen mode state crosses the
 * wire), so the GUI canvas faithfully draws those rows — but a two-line
 * prompt at the bottom of a possibly-small pane is easy to miss, and the
 * user is left typing keys with no visible reason they "do nothing".
 *
 * There is no wire-level "waiting for input" signal herdr exposes, so the
 * honest client-side signal is the screen's own bottom rows: the same text
 * `herdr pane read` shows. This module is deliberately conservative — it
 * only matches lines that *start* with a known prompt shape, on the last
 * few rows of the live screen, and the host treats a match as an advisory
 * badge, never as state it acts on by itself.
 */
import type { GhosttySession } from "../part03/session.ts";

/** screen rows inspected, counting up from the bottom of the live screen */
const TAIL_ROWS = 4;

/**
 * Line-anchored prompt shapes. Each alternative must match from the start
 * of a trimmed line so prose like "you can press enter later" in scrollback
 * output does not fire; the scan is also limited to the screen's bottom
 * rows, where these prompts actually live.
 */
const INPUT_WAIT_LINE = [
  // Vim/Neovim hit-enter: "Press ENTER or type command to continue",
  // "Press any key to continue", "Press SPACE or ENTER …"
  /^press\s+(enter|return|space|any key)\b/i,
  // Vim variant: "Hit ENTER or type command to continue"
  /^hit\s*enter\b/i,
  // less(1) / git pager: "--More--" (sometimes with a percentage tail)
  /^--\s*more\s*--/i,
  // "Press q to quit", "Press a key to continue", … — a short key name then
  // a continue/quit/exit verb
  /^press\s+\S.{0,30}?\s+to\s+(continue|quit|exit|proceed)\b/i,
];

/**
 * The first input-wait prompt line in `text` (the joined text of the
 * screen's bottom rows), or null. Pure — the caller decides which rows to
 * feed it. The returned line is the screen's own words, for the host to
 * quote back to the user.
 */
export function detectAwaitingInput(text: string): string | null {
  for (const line of text.split("\n")) {
    const trimmed = line.trim();
    if (trimmed === "") continue;
    if (INPUT_WAIT_LINE.some((pattern) => pattern.test(trimmed))) return trimmed;
  }
  return null;
}

/**
 * Read the live screen's bottom rows through the engine and return the
 * input-wait prompt they show, or null. The screen is the bottom kept rows
 * (`scrollback .. total` in history coordinates), independent of where the
 * user has scrolled the viewport — the program's prompt lives on the screen
 * even while the user reads history above it.
 *
 * Returns null on an empty/degenerate grid and lets engine errors
 * propagate to the caller's dead-engine handling.
 */
export function awaitingInput(
  session: Pick<GhosttySession, "history" | "textOf">,
  cols: number,
): string | null {
  if (cols <= 0) return null;
  const { scrollback, total } = session.history();
  if (total <= scrollback) return null;
  const from = Math.max(scrollback, total - TAIL_ROWS);
  const text = session.textOf({
    start: { x: 0, y: from },
    end: { x: cols - 1, y: total - 1 },
  });
  return detectAwaitingInput(text);
}
