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
//!   symbol (`!` for shift+1) is unrecoverable, so `key` reports the
//!   unshifted char — letters still uppercase under shift. The text
//!   channel (`input.text`) carries the real committed characters, so
//!   bypassed keys stay correct.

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

/// One cpui shortcut → [`KeyInput`]. `None` for keys with no DOM
/// equivalent (pure modifiers never reach `shortcuts`, and the editing
/// actions `WordLeft`/`Copy`/… are not `KeyCode`s).
pub fn key_input(shortcut: &Shortcut) -> Option<KeyInput> {
    let mods = shortcut.mods;
    let (code, key) = match shortcut.key {
        KeyCode::Named(named) => (code_for_named(named)?, key_for_named(named)?),
        KeyCode::Char(c) => {
            // `Char` is the unshifted char; letters uppercase under
            // shift like DOM `event.key`. Non-letter shifted symbols
            // are unrecoverable — see the module doc.
            let key = if mods.shift && c.is_ascii_alphabetic() {
                c.to_ascii_uppercase().to_string()
            } else {
                c.to_string()
            };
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

/// The frame's key presses as [`KeyInput`]s, in arrival order.
pub fn key_inputs(input: &Input) -> Vec<KeyInput> {
    input.shortcuts.iter().filter_map(key_input).collect()
}

pub fn font_size_for_key(key: &KeyInput, current: f64, initial: f64) -> Option<f64> {
    let mac = cfg!(target_os = "macos");
    if key.is_composing || key.alt_key || key.meta_key != mac || key.ctrl_key == mac {
        return None;
    }
    match key.key.as_str() {
        "=" | "+" => Some((current + 1.0).min(255.0)),
        "-" if !key.shift_key => Some((current - 1.0).max(1.0)),
        "0" if !key.shift_key => Some(initial.clamp(1.0, 255.0)),
        _ => None,
    }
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
        let k = key_input(&sc(KeyCode::Named(Key::Up), Mods::default())).unwrap();
        assert_eq!(k.code, "ArrowUp");
        assert_eq!(k.key, "ArrowUp");
        assert!(!k.shift_key && !k.ctrl_key && !k.alt_key && !k.meta_key);

        let k = key_input(&sc(KeyCode::Named(Key::Enter), Mods::default())).unwrap();
        assert_eq!(k.code, "Enter");

        // Space reports DOM key " " (single char → text-bypass path).
        let k = key_input(&sc(KeyCode::Named(Key::Space), Mods::default())).unwrap();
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
        let k = key_input(&sc(KeyCode::Char('c'), mods)).unwrap();
        assert_eq!(k.code, "KeyC");
        assert_eq!(k.key, "C"); // shift uppercases letters
        assert!(k.shift_key && k.alt_key && k.meta_key && !k.ctrl_key);

        let k = key_input(&sc(KeyCode::Char('1'), Mods::default())).unwrap();
        assert_eq!(k.code, "Digit1");
        assert_eq!(k.key, "1");

        let k = key_input(&sc(KeyCode::Char('é'), Mods::default())).unwrap();
        assert_eq!(k.code, "é");
        assert_eq!(k.key, "é");
    }

    #[test]
    fn font_chords_respect_modifiers_and_bounds() {
        let font_key = |c| key_input(&Shortcut::command(c)).unwrap();
        assert_eq!(font_size_for_key(&font_key('='), 13.0, 13.0), Some(14.0));
        assert_eq!(font_size_for_key(&font_key('+'), 13.0, 13.0), Some(14.0));
        assert_eq!(font_size_for_key(&font_key('-'), 13.0, 13.0), Some(12.0));
        assert_eq!(font_size_for_key(&font_key('0'), 20.0, 13.0), Some(13.0));
        assert_eq!(font_size_for_key(&font_key('='), 255.0, 13.0), Some(255.0));
        assert_eq!(font_size_for_key(&font_key('-'), 1.0, 13.0), Some(1.0));
        for c in ['=', '+', '-', '0'] {
            let mut key = font_key(c);
            key.alt_key = true;
            assert_eq!(font_size_for_key(&key, 13.0, 13.0), None);
            key.alt_key = false;
            key.is_composing = true;
            assert_eq!(font_size_for_key(&key, 13.0, 13.0), None);
            key.is_composing = false;
            key.ctrl_key = true;
            key.meta_key = true;
            assert_eq!(font_size_for_key(&key, 13.0, 13.0), None);
            let plain = key_input(&sc(KeyCode::Char(c), Mods::default())).unwrap();
            assert_eq!(font_size_for_key(&plain, 13.0, 13.0), None);
        }
        let mut shifted = font_key('=');
        shifted.shift_key = true;
        assert_eq!(font_size_for_key(&shifted, 13.0, 13.0), Some(14.0));
        shifted.key = "0".into();
        assert_eq!(font_size_for_key(&shifted, 13.0, 13.0), None);
        shifted.key = "-".into();
        assert_eq!(font_size_for_key(&shifted, 13.0, 13.0), None);
    }

    #[test]
    fn frame_collects_in_order() {
        let mut input = Input::default();
        input
            .shortcuts
            .push(sc(KeyCode::Named(Key::Left), Mods::default()));
        input
            .shortcuts
            .push(sc(KeyCode::Char('a'), Mods::default()));
        let keys = key_inputs(&input);
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].code, "ArrowLeft");
        assert_eq!(keys[1].code, "KeyA");
    }
}
