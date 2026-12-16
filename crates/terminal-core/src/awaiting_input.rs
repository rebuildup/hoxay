//! "The program in this pane is waiting for a keypress" detection —
//! the port of `src/lib/ghostty/input/awaiting.ts` shared by
//! both legs (issue #651, GPUI port #686, CPUI port #1248).
//!
//! Full-screen apps print their startup warnings and input-wait prompts
//! on the terminal screen itself — Vim/Neovim's hit-enter prompt after
//! a failed DSR query ("E1568 … Press ENTER or type command to
//! continue"), less/git pager's "--More--", and friends. There is no
//! wire-level "waiting for input" signal herdr exposes, so the honest
//! client-side signal is the screen's own bottom rows: the same text
//! `herdr pane read` shows. The detector is deliberately conservative —
//! it only matches lines that *start* with a known prompt shape, on
//! the last few rows of the live screen, and the host treats a match
//! as an advisory badge, never as state it acts on by itself.

use std::sync::OnceLock;

use regex::Regex;
use crate::{GhosttySession, ScreenPoint, ScreenRange};

/// Screen rows inspected, counting up from the bottom of the live
/// screen — `TAIL_ROWS` in the TS module.
const TAIL_ROWS: u64 = 4;

/// Line-anchored prompt shapes — the `INPUT_WAIT_LINE` port. Each
/// pattern must match from the start of a trimmed line so prose like
/// "you can press enter later" in scrollback output does not fire; the
/// scan is also limited to the screen's bottom rows, where these
/// prompts actually live.
fn patterns() -> &'static [Regex; 4] {
    static PATTERNS: OnceLock<[Regex; 4]> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            // Vim/Neovim hit-enter: "Press ENTER or type command to
            // continue", "Press any key to continue", "Press SPACE or
            // ENTER …"
            Regex::new(r"(?i)^press\s+(enter|return|space|any key)\b").unwrap(),
            // Vim variant: "Hit ENTER or type command to continue"
            Regex::new(r"(?i)^hit\s*enter\b").unwrap(),
            // less(1) / git pager: "--More--" (sometimes with a
            // percentage tail)
            Regex::new(r"(?i)^--\s*more\s*--").unwrap(),
            // "Press q to quit", "Press a key to continue", … — a short
            // key name then a continue/quit/exit verb
            Regex::new(r"(?i)^press\s+\S.{0,30}?\s+to\s+(continue|quit|exit|proceed)\b")
                .unwrap(),
        ]
    })
}

/// The first input-wait prompt line in `text` (the joined text of the
/// screen's bottom rows), or `None`. Pure — the caller decides which
/// rows to feed it. The returned line is the screen's own words, for
/// the host to quote back to the user.
pub fn detect_awaiting_input(text: &str) -> Option<String> {
    for line in text.split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if patterns().iter().any(|p| p.is_match(trimmed)) {
            return Some(trimmed.to_string());
        }
    }
    None
}

/// Read the live screen's bottom rows through the engine and return
/// the input-wait prompt they show, or `None` — the port of
/// `awaitingInput(session, cols)`.
///
/// The screen is the bottom kept rows (`scrollback .. total` in history
/// coordinates), independent of where the user has scrolled the
/// viewport — the program's prompt lives on the screen even while the
/// user reads history above it.
///
/// Returns `Ok(None)` on an empty/degenerate grid; engine errors
/// propagate so the caller's dead-engine handling sees them (matching
/// the TS contract).
pub fn awaiting_input(
    session: &mut GhosttySession,
    cols: u16,
) -> Result<Option<String>, String> {
    if cols == 0 {
        return Ok(None);
    }
    let history = session.history()?;
    let scrollback = u64::from(history.scrollback);
    if history.total <= scrollback {
        return Ok(None);
    }
    let from = scrollback.max(history.total.saturating_sub(TAIL_ROWS));
    let text = session.text_of(ScreenRange {
        start: ScreenPoint {
            x: 0,
            y: u32::try_from(from).unwrap_or(u32::MAX),
        },
        end: ScreenPoint {
            x: cols - 1,
            y: u32::try_from(history.total - 1).unwrap_or(u32::MAX),
        },
    })?;
    Ok(detect_awaiting_input(&text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SessionOptions, SessionWidths};

    fn detect(text: &str) -> Option<String> {
        detect_awaiting_input(text)
    }

    #[test]
    fn matches_neovim_hit_enter_prompt() {
        assert_eq!(
            detect(
                [
                    "E1568: Terminal did not respond to DSR request for 'background' color.",
                    "Startup may be slower. :help 'ttyfast'",
                    "Press ENTER or type command to continue",
                ]
                .join("\n")
                .as_str(),
            )
            .as_deref(),
            Some("Press ENTER or type command to continue")
        );
    }

    #[test]
    fn matches_pager_and_generic_key_wait_prompts() {
        for (input, expected) in [
            ("--More--", "--More--"),
            ("--More--(50%)", "--More--(50%)"),
            ("Press any key to continue", "Press any key to continue"),
            (
                "Hit ENTER or type command to continue",
                "Hit ENTER or type command to continue",
            ),
            ("Press q to quit", "Press q to quit"),
            (
                "Press SPACE or ENTER to continue",
                "Press SPACE or ENTER to continue",
            ),
            ("press enter to continue", "press enter to continue"),
        ] {
            assert_eq!(detect(input).as_deref(), Some(expected), "input: {input}");
        }
    }

    #[test]
    fn does_not_match_ordinary_screen_text() {
        for input in [
            "user@host ~ %",
            "",
            "   \n\t",
            // prose mentioning the words mid-line must not fire —
            // prompts are line-anchored
            "the docs say press enter to continue later",
            "remember to press any key when done",
            "output line\nPress",
        ] {
            assert_eq!(detect(input), None, "input: {input:?}");
        }
    }

    #[test]
    fn matches_when_prompt_is_one_line_among_several() {
        assert_eq!(
            detect(
                [
                    "~",
                    "~",
                    "file.txt  1,1  All",
                    "Press ENTER or type command to continue",
                ]
                .join("\n")
                .as_str(),
            )
            .as_deref(),
            Some("Press ENTER or type command to continue")
        );
    }

    fn engine(cols: u16, rows: u16) -> GhosttySession {
        GhosttySession::new(SessionOptions {
            cols,
            rows,
            widths: SessionWidths::Core,
            scrollback_lines: Some(100),
            ..Default::default()
        })
        .unwrap()
    }

    #[test]
    fn finds_prompt_on_bottom_rows_of_attach_blit() {
        // The attach stream is a server-side screen blit:
        // absolute-positioned rows, no alternate-screen mode state
        // (verified against herdr 0.9.5, issue #651). This is the shape
        // a waiting full-screen app produces.
        let blit_row = |y: u16, text: &str| format!("\x1b[{};1H{:<80}", y, text);
        let mut s = engine(80, 24);
        let stream = format!(
            "\x1b[?2026h\x1b[?25l\x1b[2J{}{}{}\x1b[24;40H\x1b[?25h",
            blit_row(1, "FAKE-TUI running"),
            blit_row(23, "E1568: Terminal did not respond to DSR request for 'background' color."),
            blit_row(24, "Press ENTER or type command to continue"),
        );
        s.write(stream.as_bytes()).unwrap();
        assert_eq!(
            awaiting_input(&mut s, 80).unwrap().as_deref(),
            Some("Press ENTER or type command to continue")
        );
        // the next blit (the app redrew after the keypress) clears the
        // badge
        s.write(
            format!(
                "\x1b[?2026h\x1b[?25l{}\x1b[?25h\x1b[?2026l",
                blit_row(24, "nvim651.txt  1,1  All")
            )
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(awaiting_input(&mut s, 80).unwrap(), None);
    }

    #[test]
    fn stays_quiet_on_ordinary_shell_screen() {
        let mut s = engine(80, 24);
        s.write(b"\x1b[2J\x1b[Hrebui@mac ~ % ls\r\nfile1  file2\r\nrebui@mac ~ % ")
            .unwrap();
        assert_eq!(awaiting_input(&mut s, 80).unwrap(), None);
    }
}
