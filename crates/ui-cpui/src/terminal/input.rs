//! cpui `Input`/`Shortcut` → `terminal-surface` plain-data input —
//! the CPUI counterpart of `terminal-view/src/gpui_input.rs` (issue
//! #938, slice 3).
//!
//! Two documented gaps versus the GPUI/DOM paths:
//!
//! - cpui delivers per-frame *press* events only: `input.shortcuts`
//!   has no key-up and no auto-repeat flag, so kitty-keyboard
//!   release/repeat reporting and the surface's `pressed` set see
//!   `"press"` actions exclusively.
//! - `KeyCode::Char` carries the *unshifted* character; the shifted
//!   symbol (`!` for shift+1) is unrecoverable from the shortcut
//!   alone. `Input::key_texts` (hoxay patch) carries the produced
//!   text per keystroke — the DOM `event.key` / GPUI `key_char`
//!   equivalent — and [`key_input`] prefers it, so shifted symbols
//!   reach the encoder contract unchanged (issue #1227). The text
//!   channel (`input.text`) still carries the real committed
//!   characters for the bypass path.

use cpui::{Input, Key, KeyCode, Shortcut};
use terminal_surface::{KeyInput, PointerInput, WheelInput};

/// DOM `event.code` for a named editing key — the `code_for_key` port.
fn code_for_named(key: Key) -> Option<&'static str> {
    Some(match key {
        Key::Enter => "Enter",
        Key::Escape => "Escape",
        Key::Backspace => "Backspace",
        Key::Tab => "Tab",
        Key::Delete => "Delete",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::Up => "ArrowUp",
        Key::Down => "ArrowDown",
        Key::Left => "ArrowLeft",
        Key::Right => "ArrowRight",
        Key::Space => "Space",
        Key::F1 => "F1",
        Key::F2 => "F2",
        Key::F3 => "F3",
        Key::F4 => "F4",
        Key::F5 => "F5",
        Key::F6 => "F6",
        Key::F7 => "F7",
        Key::F8 => "F8",
        Key::F9 => "F9",
        Key::F10 => "F10",
        Key::F11 => "F11",
        Key::F12 => "F12",
        _ => return None,
    })
}

/// DOM `event.key` for a named key.
fn key_for_named(key: Key) -> Option<&'static str> {
    Some(match key {
        Key::Enter => "Enter",
        Key::Escape => "Escape",
        Key::Backspace => "Backspace",
        Key::Tab => "Tab",
        Key::Delete => "Delete",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::Up => "ArrowUp",
        Key::Down => "ArrowDown",
        Key::Left => "ArrowLeft",
        Key::Right => "ArrowRight",
        // DOM `event.key` for space is a single space — utf16 len 1,
        // so it takes the surface's text-bypass path like a typed char.
        Key::Space => " ",
        Key::F1 => "F1",
        Key::F2 => "F2",
        Key::F3 => "F3",
        Key::F4 => "F4",
        Key::F5 => "F5",
        Key::F6 => "F6",
        Key::F7 => "F7",
        Key::F8 => "F8",
        Key::F9 => "F9",
        Key::F10 => "F10",
        Key::F11 => "F11",
        Key::F12 => "F12",
        _ => return None,
    })
}

/// DOM `event.code` for a character key: `KeyX`/`DigitN` for ASCII
/// alphanumerics, the char itself otherwise (same fallback as
/// `code_for_key`).
fn code_for_char(c: char) -> String {
    if c.is_ascii_alphabetic() {
        format!("Key{}", c.to_ascii_uppercase())
    } else if c.is_ascii_digit() {
        format!("Digit{c}")
    } else {
        c.to_string()
    }
}

/// One cpui shortcut → [`KeyInput`]. `produced` is the keystroke's
/// would-be-inserted text (`Input::key_texts`); when present it is
/// the DOM `event.key` the surface contract expects — shifted
/// symbols included. `None` for keys with no DOM
/// equivalent (pure modifiers never reach `shortcuts`, and the editing
/// actions `WordLeft`/`Copy`/… are not `KeyCode`s).
pub fn key_input(shortcut: &Shortcut, produced: Option<&str>) -> Option<KeyInput> {
    let mods = shortcut.mods;
    let (code, key) = match shortcut.key {
        KeyCode::Named(named) => (code_for_named(named)?, key_for_named(named)?),
        KeyCode::Char(c) => {
            // `Char` is the unshifted char; the produced text carries
            // the real character (`|` for shift+\). Without it,
            // letters uppercase under shift like DOM `event.key`;
            // other shifted symbols stay unrecoverable.
            let key = produced
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if mods.shift && c.is_ascii_alphabetic() {
                        c.to_ascii_uppercase().to_string()
                    } else {
                        c.to_string()
                    }
                });
            // `key` borrows from a temporary in the Char arm — return
            // owned Strings instead (see below).
            return Some(KeyInput {
                code: code_for_char(c),
                key,
                key_code: 0,
                repeat: false,
                shift_key: mods.shift,
                ctrl_key: mods.ctrl,
                alt_key: mods.alt,
                meta_key: mods.cmd,
                is_composing: false,
            });
        }
    };
    Some(KeyInput {
        code: code.to_string(),
        key: key.to_string(),
        key_code: 0,
        repeat: false,
        shift_key: mods.shift,
        ctrl_key: mods.ctrl,
        alt_key: mods.alt,
        meta_key: mods.cmd,
        is_composing: false,
    })
}

/// The frame's key presses as [`KeyInput`]s, in arrival order. Each
/// keystroke's produced text (`Input::key_texts`) is passed through
/// when present — frames shorter than `shortcuts` (synthetic input)
/// fall back to the unshifted-char approximation.
pub fn key_inputs(input: &Input) -> Vec<KeyInput> {
    input
        .shortcuts
        .iter()
        .enumerate()
        .filter_map(|(i, s)| key_input(s, input.key_texts.get(i).and_then(|t| t.as_deref())))
        .collect()
}

/// The frame's committed text (typed chars, IME commits, paste via the
/// platform chord). The surface decides bypass-vs-encode per key; this
/// channel only ever carries insertable text.
pub fn committed_text(input: &Input) -> &str {
    &input.text
}

// ---- pointer / wheel -------------------------------------------------
//
// cpui's `Input` is a per-frame aggregate, not an event stream. The
// vendored patch (PATCH.md "Fifteenth addition") gives every mouse
// button press/release edges plus held state (`pressed`/`released`/
// `down`, `secondary`/`secondary_released`/`secondary_down`,
// `middle`/`middle_released`/`middle_down`) and the raw `ctrl`/`alt`
// modifiers. `feed_pointer` on `TerminalSurface` sequences these into
// `pointer_*`/`wheel` calls. Remaining gap: multi-button chords (two
// buttons held at once) collapse to the highest-priority held button —
// the DOM reports `buttons` bitmasks the SGR encoding does not need.

/// Position + button + modifiers → [`PointerInput`]. `button` uses the
/// DOM numbering (0 left, 1 middle, 2 right, -1 none/hover).
pub fn pointer_input(
    button: i64,
    x: f64,
    y: f64,
    shift: bool,
    ctrl: bool,
    alt: bool,
    at: f64,
) -> PointerInput {
    PointerInput {
        button,
        shift_key: shift,
        ctrl_key: ctrl,
        alt_key: alt,
        client_x: x,
        client_y: y,
        at,
    }
}

/// Scroll delta → [`WheelInput`]. cpui reports wheel deltas in logical
/// pixels, positive down/right — the same sign convention as DOM
/// `deltaY`/`deltaX`, so values pass through unconverted.
pub fn wheel_input(
    delta_x: f64,
    delta_y: f64,
    shift: bool,
    ctrl: bool,
    alt: bool,
    x: f64,
    y: f64,
) -> WheelInput {
    WheelInput {
        delta_x,
        delta_y,
        shift_key: shift,
        ctrl_key: ctrl,
        alt_key: alt,
        client_x: x,
        client_y: y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::Mods;

    fn sc(key: KeyCode, mods: Mods) -> Shortcut {
        Shortcut { key, mods }
    }

    #[test]
    fn named_keys_map_to_dom_codes() {
        let k = key_input(&sc(KeyCode::Named(Key::Up), Mods::default()), None).unwrap();
        assert_eq!(k.code, "ArrowUp");
        assert_eq!(k.key, "ArrowUp");
        assert!(!k.shift_key && !k.ctrl_key && !k.alt_key && !k.meta_key);

        let k = key_input(&sc(KeyCode::Named(Key::Enter), Mods::default()), None).unwrap();
        assert_eq!(k.code, "Enter");

        // Space reports DOM key " " (single char → text-bypass path).
        let k = key_input(&sc(KeyCode::Named(Key::Space), Mods::default()), None).unwrap();
        assert_eq!(k.code, "Space");
        assert_eq!(k.key, " ");
    }

    #[test]
    fn modifiers_and_chars_map() {
        let mods = Mods {
            cmd: true,
            ctrl: false,
            alt: true,
            shift: true,
        };
        let k = key_input(&sc(KeyCode::Char('c'), mods), None).unwrap();
        assert_eq!(k.code, "KeyC");
        assert_eq!(k.key, "C"); // shift uppercases letters
        assert!(k.shift_key && k.alt_key && k.meta_key && !k.ctrl_key);

        let k = key_input(&sc(KeyCode::Char('1'), Mods::default()), None).unwrap();
        assert_eq!(k.code, "Digit1");
        assert_eq!(k.key, "1");

        let k = key_input(&sc(KeyCode::Char('é'), Mods::default()), None).unwrap();
        assert_eq!(k.code, "é");
        assert_eq!(k.key, "é");
    }

    #[test]
    fn produced_text_wins_over_unshifted_char() {
        // `KeyCode::Char` only knows the unshifted char; the produced
        // text (DOM `event.key` parity) carries the shifted symbol.
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        let k = key_input(&sc(KeyCode::Char('1'), shift), Some("!")).unwrap();
        assert_eq!(k.key, "!");
        assert!(k.shift_key);

        // Backslash shifted produces `|` on a US layout — the exact
        // character reaches the encoder contract.
        let k = key_input(&sc(KeyCode::Char('\\'), shift), Some("|")).unwrap();
        assert_eq!(k.key, "|");

        // Multi-char produced text (dead-key compositions) passes
        // through verbatim.
        let k = key_input(&sc(KeyCode::Char('a'), Mods::default()), Some("á"))
            .unwrap();
        assert_eq!(k.key, "á");
    }

    #[test]
    fn frame_collects_in_order() {
        let mut input = Input::default();
        input
            .shortcuts
            .push(sc(KeyCode::Named(Key::Left), Mods::default()));
        input.key_texts.push(None);
        input
            .shortcuts
            .push(sc(KeyCode::Char('a'), Mods::default()));
        input.key_texts.push(Some("a".to_string()));
        let keys = key_inputs(&input);
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].code, "ArrowLeft");
        assert_eq!(keys[1].code, "KeyA");

        // A frame whose `key_texts` is shorter (synthetic input) still
        // collects every shortcut via the fallback path.
        input.key_texts.clear();
        assert_eq!(key_inputs(&input).len(), 2);
    }
}
