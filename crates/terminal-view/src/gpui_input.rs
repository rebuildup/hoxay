//! GPUI event → `terminal-surface` plain-data input conversion.
//!
//! The surface consumes DOM-shaped plain data (`KeyInput`,
//! `PointerInput`, `WheelInput`); GPUI events carry different fields, so
//! this module is the single translation point. Two documented gaps
//! versus the DOM path:
//!
//! - `event.code` does not exist on GPUI keystrokes — [`code_for_key`]
//!   synthesises the DOM code from the key name (`KeyA`, `Enter`,
//!   `ArrowUp`, …). Physical-vs-logical key identity on non-US layouts
//!   is approximated; `key_char` still carries the typed character.
//! - `keyCode` has no GPUI equivalent — it is emitted as `0`; the IME
//!   `229` sentinel is covered by the explicit `is_composing` flag the
//!   view sets from its composition state.

use gpui::{Keystroke, Modifiers, MouseButton, NavigationDirection};
use terminal_surface::{KeyInput, PointerInput, WheelInput};

/// `(shift, ctrl, alt, meta)` from GPUI modifiers. `platform` (cmd/super)
/// maps to meta, matching the DOM `metaKey` the surface expects.
pub fn surface_modifiers(m: &Modifiers) -> (bool, bool, bool, bool) {
    (m.shift, m.control, m.alt, m.platform)
}

/// Synthesize a DOM `event.code` from a GPUI keystroke key name.
/// Returns the key unchanged when no DOM code applies —
/// `engine_key_for` then yields `None` and the surface falls back to
/// the text-input path, same as an unnamed DOM key.
pub fn code_for_key(key: &str) -> String {
    match key {
        "enter" => return "Enter".into(),
        "escape" => return "Escape".into(),
        "backspace" => return "Backspace".into(),
        "tab" => return "Tab".into(),
        "delete" => return "Delete".into(),
        "insert" => return "Insert".into(),
        "home" => return "Home".into(),
        "end" => return "End".into(),
        "pageup" => return "PageUp".into(),
        "pagedown" => return "PageDown".into(),
        "up" => return "ArrowUp".into(),
        "down" => return "ArrowDown".into(),
        "left" => return "ArrowLeft".into(),
        "right" => return "ArrowRight".into(),
        "space" => return "Space".into(),
        "shift" => return "ShiftLeft".into(),
        "control" => return "ControlLeft".into(),
        "alt" => return "AltLeft".into(),
        "platform" => return "MetaLeft".into(),
        _ => {}
    }
    let lower = key.to_ascii_lowercase();
    if lower == key && lower.len() == 2 && lower.starts_with('f') {
        if let Ok(n) = lower[1..].parse::<u32>() {
            if (1..=24).contains(&n) {
                return format!("F{n}");
            }
        }
    }
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_alphabetic() {
            return format!("Key{}", c.to_ascii_uppercase());
        }
        if c.is_ascii_digit() {
            return format!("Digit{c}");
        }
    }
    key.to_string()
}

/// GPUI key name → DOM `event.key` for named keys. `dom_key`'s contract
/// is DOM-shaped data and the canonical registry's trigger keys and
/// `keyArgs` are DOM names (`"ArrowLeft"`, `"PageUp"`, `"F6"`) — GPUI's
/// lowercase spellings (`"left"`, `"pageup"`, `"f6"`) must not leak
/// into `KeyInput.key` or keyArgs lookups miss every direction.
fn dom_key_name(key: &str) -> String {
    match key {
        "enter" => return "Enter".into(),
        "escape" => return "Escape".into(),
        "backspace" => return "Backspace".into(),
        "tab" => return "Tab".into(),
        "delete" => return "Delete".into(),
        "insert" => return "Insert".into(),
        "home" => return "Home".into(),
        "end" => return "End".into(),
        "pageup" => return "PageUp".into(),
        "pagedown" => return "PageDown".into(),
        "up" => return "ArrowUp".into(),
        "down" => return "ArrowDown".into(),
        "left" => return "ArrowLeft".into(),
        "right" => return "ArrowRight".into(),
        "space" => return " ".into(),
        "shift" => return "Shift".into(),
        "control" => return "Control".into(),
        "alt" => return "Alt".into(),
        "platform" => return "Meta".into(),
        _ => {}
    }
    let lower = key.to_ascii_lowercase();
    if lower == key && lower.len() >= 2 && lower.starts_with('f') {
        if let Ok(n) = lower[1..].parse::<u32>() {
            if (1..=24).contains(&n) {
                return format!("F{n}");
            }
        }
    }
    key.to_string()
}

/// The DOM `event.key` a keystroke carries. GPUI's `key_char` is the
/// text the key would *insert* — for named keys that is a control
/// character (`"\n"` for enter, `"\t"` for tab on macOS), which must not
/// stand in for `event.key`: DOM reports `"Enter"`/`"Tab"` there. A
/// single-char `key` takes the surface's `bypasses_key_encoder` path and
/// reaches the pane through `insertText` as a raw LF — Enter then sends
/// `0x0A` instead of the encoder's `0x0D`, which raw-key readers (e.g.
/// claude's trust dialog) ignore. Printable `key_char`s (space, shifted
/// letters, IME-produced characters) still win, matching DOM `event.key`.
fn dom_key(keystroke: &Keystroke) -> String {
    let named = keystroke.key.chars().count() != 1;
    match &keystroke.key_char {
        Some(c) if !(named && c.chars().all(|ch| ch.is_control())) => c.clone(),
        _ => dom_key_name(&keystroke.key),
    }
}

/// Keystroke → [`KeyInput`]. `is_held` maps to DOM `repeat` (GPUI
/// re-fires `KeyDownEvent` with `is_held` during auto-repeat);
/// `is_composing` is the view's composition state — GPUI has no
/// per-event composing flag, so the marked-text tracker supplies it.
/// `key` is [`dom_key`] — `key_char` for character keys, the key name
/// for named keys — the same value DOM `event.key` carries.
pub fn key_input(keystroke: &Keystroke, is_held: bool, is_composing: bool) -> KeyInput {
    let (shift, ctrl, alt, meta) = surface_modifiers(&keystroke.modifiers);
    KeyInput {
        code: code_for_key(&keystroke.key),
        key: dom_key(keystroke),
        key_code: 0,
        repeat: is_held,
        shift_key: shift,
        ctrl_key: ctrl,
        alt_key: alt,
        meta_key: meta,
        is_composing,
    }
}

/// Pane-find chord (issue #750) — resolved through the canonical
/// `shared/keybinds.json` registry (`pane.find`, leg `herdr-ui`) so
/// the surface swallow and the shell dispatch can never diverge. The
/// view swallows the chord so it never reaches the pty; the shell
/// layer owns the find bar UI.
pub fn is_find_chord(keystroke: &Keystroke) -> bool {
    let m = &keystroke.modifiers;
    keybinds::effective_matches_action(
        "pane.find",
        &dom_key(keystroke),
        keybinds::KeyMods {
            meta: m.platform,
            ctrl: m.control,
            alt: m.alt,
            shift: m.shift,
        },
        "pane",
        "herdr-ui",
    )
}

/// Keystroke → scrollback copy-mode key (issue #1265) — port of the
/// Electron `copyKeyFromEvent`: bare ctrl+char → [`CopyKey::Ctrl`],
/// named keys, else the single shift-resolved char. Modified combos the
/// model must not see (meta, alt, ctrl+named) return `None` — the mode
/// still swallows the event.
pub fn copy_key(keystroke: &Keystroke) -> Option<terminal_surface::scrollback_mode::CopyKey> {
    use terminal_surface::scrollback_mode::CopyKey;
    let m = &keystroke.modifiers;
    let key = dom_key(keystroke);
    if m.control && !m.platform && !m.alt && key.chars().count() == 1 {
        return key
            .chars()
            .next()
            .map(|c| CopyKey::Ctrl(c.to_ascii_lowercase()));
    }
    if m.platform || m.control || m.alt {
        return None;
    }
    let named = match key.as_str() {
        "escape" => Some("Escape"),
        "enter" => Some("Enter"),
        "backspace" => Some("Backspace"),
        "delete" => Some("Delete"),
        "left" => Some("Left"),
        "right" => Some("Right"),
        "up" => Some("Up"),
        "down" => Some("Down"),
        "home" => Some("Home"),
        "end" => Some("End"),
        "pageup" => Some("PageUp"),
        "pagedown" => Some("PageDown"),
        _ => None,
    };
    if let Some(n) = named {
        return Some(CopyKey::Named(n));
    }
    if key.chars().count() == 1 {
        return key.chars().next().map(CopyKey::Char);
    }
    None
}

/// Scrollback copy-mode entry chord (issue #1265) — resolved through
/// the canonical `shared/keybinds.json` registry
/// (`pane.scrollback_mode`, leg `herdr-ui`) so dispatch and the help
/// overlay can never diverge. The view swallows the chord so it never
/// reaches the pty.
pub fn is_scrollback_entry_chord(keystroke: &Keystroke) -> bool {
    let m = &keystroke.modifiers;
    keybinds::matches_action(
        "pane.scrollback_mode",
        &dom_key(keystroke),
        keybinds::KeyMods {
            meta: m.platform,
            ctrl: m.control,
            alt: m.alt,
            shift: m.shift,
        },
        "pane",
        "herdr-ui",
    )
}

/// GPUI mouse button → DOM `event.button` numbering (0 left, 1 middle,
/// 2 right, 3/4 navigate back/forward).
pub fn dom_button(button: MouseButton) -> i64 {
    match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::Navigate(NavigationDirection::Back) => 3,
        MouseButton::Navigate(NavigationDirection::Forward) => 4,
    }
}

/// Position + modifiers + button → [`PointerInput`]. `at` is the
/// injected clock (TS `performance.now()`) for click counting.
pub fn pointer_input(button: i64, x: f64, y: f64, modifiers: &Modifiers, at: f64) -> PointerInput {
    let (shift, ctrl, alt, meta) = surface_modifiers(modifiers);
    let _ = meta; // PointerInput carries no meta — matches the DOM path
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

/// Scroll delta → [`WheelInput`]. `ScrollDelta::Lines` converts at the
/// surface's `WHEEL_PIXELS_PER_LINE` (40 px) so the core's pixel math
/// sees the same magnitudes the DOM `deltaY` produced; `Pixels` passes
/// through and sets `pixel_delta` so the core accumulates sub-line
/// remainders (issue #1603 — the Alacritty `scroll_px` port).
/// `client_x/y` locate the wheel target cell.
pub fn wheel_input(
    delta_x: f64,
    delta_y: f64,
    pixel_delta: bool,
    modifiers: &Modifiers,
    x: f64,
    y: f64,
) -> WheelInput {
    let (shift, ctrl, alt, _meta) = surface_modifiers(modifiers);
    WheelInput {
        delta_x,
        delta_y,
        pixel_delta,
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

    fn ks(key: &str, key_char: Option<&str>) -> Keystroke {
        Keystroke {
            modifiers: Modifiers::default(),
            key: key.to_string(),
            key_char: key_char.map(str::to_string),
        }
    }

    #[test]
    fn synthesizes_dom_codes() {
        assert_eq!(code_for_key("a"), "KeyA");
        assert_eq!(code_for_key("5"), "Digit5");
        assert_eq!(code_for_key("enter"), "Enter");
        assert_eq!(code_for_key("escape"), "Escape");
        assert_eq!(code_for_key("up"), "ArrowUp");
        assert_eq!(code_for_key("f5"), "F5");
        assert_eq!(code_for_key("space"), "Space");
        assert_eq!(code_for_key("!"), "!");
    }

    #[test]
    fn key_input_prefers_key_char() {
        let k = ks("s", Some("ß"));
        let input = key_input(&k, false, false);
        assert_eq!(input.key, "ß");
        assert_eq!(input.code, "KeyS");
        let k = ks("a", Some("A"));
        assert_eq!(key_input(&k, false, false).key, "A");
        let k = ks("enter", None);
        assert_eq!(key_input(&k, false, false).key, "Enter");
    }

    #[test]
    fn named_keys_keep_their_name_over_control_key_char() {
        // macOS GPUI reports key_char "\n" for enter and "\t" for tab —
        // DOM `event.key` is "Enter"/"Tab". Taking key_char here would
        // route the key through the single-char bypass and reach the
        // pane as a raw LF via insertText instead of the encoder's CR.
        let k = ks("enter", Some("\n"));
        let input = key_input(&k, false, false);
        assert_eq!(input.key, "Enter");
        assert_eq!(input.code, "Enter");
        let k = ks("tab", Some("\t"));
        let input = key_input(&k, false, false);
        assert_eq!(input.key, "Tab");
        assert_eq!(input.code, "Tab");
        // space's key_char " " is printable — DOM event.key is " " too,
        // so the bypass/text path must be preserved.
        let k = ks("space", Some(" "));
        assert_eq!(key_input(&k, false, false).key, " ");
    }

    #[test]
    fn find_chord_matches_ts_predicate() {
        let chord = |control, alt, shift, platform| Keystroke {
            modifiers: Modifiers {
                control,
                alt,
                shift,
                platform,
                function: false,
            },
            key: "f".to_string(),
            key_char: None,
        };
        // meta+f (⌘F), shift unconstrained in this branch
        assert!(is_find_chord(&chord(false, false, false, true)));
        assert!(is_find_chord(&chord(false, false, true, true)));
        // ctrl+shift+f (Ctrl+Shift+F)
        assert!(is_find_chord(&chord(true, false, true, false)));
        // rejections: alt held, ctrl without shift, both ctrl+meta,
        // plain f, wrong key
        assert!(!is_find_chord(&chord(false, true, false, true)));
        assert!(!is_find_chord(&chord(true, false, false, false)));
        assert!(!is_find_chord(&chord(true, false, false, true)));
        assert!(!is_find_chord(&Keystroke {
            modifiers: Modifiers::default(),
            key: "f".to_string(),
            key_char: None,
        }));
        assert!(!is_find_chord(&Keystroke {
            modifiers: Modifiers {
                platform: true,
                ..Modifiers::default()
            },
            key: "g".to_string(),
            key_char: None,
        }));
    }

    #[test]
    fn scrollback_entry_chord_matches_registry() {
        // `pane.scrollback_mode` (shared/keybinds.json): ⌘⇧B on macOS,
        // Ctrl+Shift+B elsewhere — os-gated triggers, so the off-platform
        // chord must NOT match on this build.
        let chord = |control, alt, shift, platform| Keystroke {
            modifiers: Modifiers {
                control,
                alt,
                shift,
                platform,
                function: false,
            },
            key: "b".to_string(),
            key_char: None,
        };
        if cfg!(target_os = "macos") {
            assert!(is_scrollback_entry_chord(&chord(false, false, true, true)));
            assert!(!is_scrollback_entry_chord(&chord(false, false, false, true)));
            assert!(!is_scrollback_entry_chord(&chord(true, false, true, false)));
            assert!(!is_scrollback_entry_chord(&chord(false, true, true, true)));
        } else {
            assert!(is_scrollback_entry_chord(&chord(true, false, true, false)));
            assert!(!is_scrollback_entry_chord(&chord(false, false, true, true)));
            assert!(!is_scrollback_entry_chord(&chord(true, false, false, false)));
        }
        // wrong key never enters
        assert!(!is_scrollback_entry_chord(&Keystroke {
            modifiers: Modifiers {
                platform: true,
                shift: true,
                ..Modifiers::default()
            },
            key: "f".to_string(),
            key_char: None,
        }));
    }

    #[test]
    fn modifiers_map_platform_to_meta() {
        let m = Modifiers {
            control: true,
            alt: false,
            shift: true,
            platform: true,
            function: false,
        };
        let (s, c, a, meta) = surface_modifiers(&m);
        assert!(s && c && !a && meta);
    }
}
