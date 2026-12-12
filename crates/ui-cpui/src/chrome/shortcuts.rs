//! Keyboard-shortcut model — port of `src/lib/prefs/shortcuts.ts` and the
//! shell chords that consume it (`src/App.tsx` palette toggle,
//! `src/AppShell.tsx` sidebar toggle,
//! `src/shell/canvas/workspace.tsx` pane-focus arrows,
//! `src/components/pane/terminal.tsx` find chord, and the
//! `src/shell/overlays/CommandMenu.tsx` hint labels).
//!
//! Semantics preserved from the TS implementation:
//!
//! - `mod` means Meta on macOS and Ctrl elsewhere (`modKey`); only
//!   explicit modifier combos match, so plain typing is never
//!   intercepted.
//! - `matchShortcut` checks `key` case-insensitively and only constrains
//!   the modifier fields the spec sets (`mod`/`shift`/`alt`).
//! - The palette chord is the exception: `App.tsx` accepts Meta **or**
//!   Ctrl on every platform (`metaKey || ctrlKey`), not the `modKey`
//!   rule — see [`palette_chord`].
//! - "IME/composition keys never trigger shortcuts": every binding
//!   requires an explicit modifier chord, so unmodified IME input cannot
//!   match. Documented residual: a *modified* keystroke produced by an
//!   IME would still match — same exposure the DOM handler has.
//! - cpui `Mods` has no `meta`/`super` field off-Apple (`cmd` is only
//!   populated on macOS/iOS), so DOM `metaKey` on Windows/Linux — the
//!   Win/Super key — is unrepresentable. The pane-focus and find chords
//!   required `!metaKey`; on non-Apple hosts that conjunct is vacuously
//!   true in cpui where the DOM could still see a held Super key. Same
//!   class of residual the GPUI port documented.
//!
//! "Unbound keys pass to terminal": callers only act on declared chords;
//! everything else falls through to the focused surface.

use cpui::{Key, KeyCode, Mods, Shortcut};

/// `isMacPlatform()` — the `mod` rule is compile-time per target, same
/// as the TS navigator check being effectively per-OS.
pub fn is_mac() -> bool {
    cfg!(target_os = "macos")
}

/// DOM `KeyboardEvent` modifier view for [`matches`]. `meta` is the
/// DOM `metaKey` (Cmd on macOS, Win/Super elsewhere); callers map their
/// platform event onto this so the spec rules stay platform-neutral.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DomMods {
    pub meta: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl DomMods {
    /// Project cpui's pressed-modifier set. `cmd` only exists on
    /// Apple platforms, matching the DOM `metaKey` there; off-Apple the
    /// DOM `metaKey` (Super) has no cpui representation and stays false.
    pub fn from_cpui(mods: &Mods) -> Self {
        DomMods {
            meta: mods.cmd,
            ctrl: mods.ctrl,
            alt: mods.alt,
            shift: mods.shift,
        }
    }
}

/// `isEditableTarget(target)`: DOM `input`/`textarea`/`select` or
/// `contentEditable`. The cpui analogue is the kind of widget holding
/// keyboard focus — text-entry widgets claim editing keys themselves,
/// while terminal surfaces are *not* editable targets (the DOM
/// `.ghostty-input` exception is structural here: a focused terminal
/// never reports as editable).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusTarget {
    /// A text-entry widget (`ui.text_input`, dialog fields, …).
    EditableText,
    /// A terminal surface — keys belong to the pane, chords still fire.
    Terminal,
    /// Anything else (buttons, lists, surfaces without key ownership).
    Other,
}

/// `isEditableTarget` — true only for text-entry focus. `Terminal` maps
/// to the DOM `.ghostty-input` exemption: the hidden input *is* editable
/// in the DOM but the pane-focus guard explicitly lets chords through.
pub fn is_editable_target(target: FocusTarget) -> bool {
    target == FocusTarget::EditableText
}

/// `modKey(event)`: Meta on macOS, Ctrl elsewhere.
pub fn mod_active(mods: &DomMods) -> bool {
    if is_mac() {
        mods.meta
    } else {
        mods.ctrl
    }
}

/// A shortcut spec mirroring `{ key, mod?, shift?, alt? }` from
/// `matchShortcut`. `None` leaves that modifier unconstrained.
#[derive(Debug, Clone, Copy)]
pub struct ShortcutSpec {
    pub key: &'static str,
    /// `spec.mod` — compared against [`mod_active`] (platform-aware).
    pub modifier: Option<bool>,
    /// `spec.shift`.
    pub shift: Option<bool>,
    /// `spec.alt`.
    pub alt: Option<bool>,
}

impl ShortcutSpec {
    /// `{ key, mod: true }` shorthand for the common case.
    pub const fn mod_key(key: &'static str) -> Self {
        Self {
            key,
            modifier: Some(true),
            shift: None,
            alt: None,
        }
    }
}

/// `matchShortcut` — true when `key` matches case-insensitively and
/// every specified modifier equals its required value.
pub fn matches(spec: &ShortcutSpec, key: &str, mods: &DomMods) -> bool {
    if !key.eq_ignore_ascii_case(spec.key) {
        return false;
    }
    if let Some(required) = spec.modifier {
        if mod_active(mods) != required {
            return false;
        }
    }
    if let Some(required) = spec.shift {
        if mods.shift != required {
            return false;
        }
    }
    if let Some(required) = spec.alt {
        if mods.alt != required {
            return false;
        }
    }
    true
}

/* ------------------------- shell bindings ---------------------------- */

/// `App.tsx` global chord: `(metaKey || ctrlKey) && key === "k"` —
/// toggles the command palette on every platform. Deliberately NOT the
/// `modKey` rule: Ctrl+K works on macOS and Cmd/Meta+K works elsewhere
/// in the TS client. Shift/alt are unconstrained, exactly like the DOM
/// predicate, so ⌥⌘K also toggles.
pub fn palette_chord(key: KeyCode, mods: &Mods) -> bool {
    key == KeyCode::Char('k') && (mods.cmd || mods.ctrl)
}

/// `App.tsx` help chord (issue #1287): `mod && !alt && key === "/"`
/// toggles the keyboard-shortcut help overlay. `mod` follows the
/// platform rule (cmd on macOS, ctrl elsewhere) — the DOM
/// `isMacPlatform() ? metaKey : ctrlKey` predicate, NOT the palette
/// chord's `meta||ctrl` exception.
pub fn help_chord(key: KeyCode, mods: &Mods) -> bool {
    if key != KeyCode::Char('/') || mods.alt {
        return false;
    }
    if is_mac() {
        mods.cmd
    } else {
        mods.ctrl
    }
}

/// `AppShell.tsx` sidebar chord: `metaKey && key === "b"`, registered
/// on the capture phase before other handlers. `metaKey` maps to cpui
/// `cmd`, which the platform layer only sets on Apple — so this is
/// effectively macOS-only, matching the TS `⌘B` hint gate
/// (`isMacPlatform()`). Alt/shift are unconstrained like the DOM check
/// (⌥⌘B also toggles the sidebar in the Electron client — there is no
/// separate right-panel chord here; that binding is GPUI-side T3 parity
/// in `crates/herdr-ui`, not part of this capability's src_paths).
pub fn sidebar_chord(key: KeyCode, mods: &Mods) -> bool {
    key == KeyCode::Char('b') && mods.cmd
}

/// `WorkspaceCanvas.tsx` pane-focus chord: macOS `meta && !ctrl &&
/// !alt`, elsewhere `ctrl && alt && !meta`, plus an arrow key. Shift is
/// unconstrained (⌘⇧← works). Returns the `pane.focus_direction`
/// direction for arrow keys, `None` for everything else — callers still
/// owe the editable-target and overlay guards ([`is_editable_target`],
/// dialog/menu/palette checks) before dispatching.
pub fn pane_focus_chord(key: KeyCode, mods: &Mods) -> Option<&'static str> {
    let direction = match key {
        KeyCode::Named(Key::Left) => "left",
        KeyCode::Named(Key::Right) => "right",
        KeyCode::Named(Key::Up) => "up",
        KeyCode::Named(Key::Down) => "down",
        _ => return None,
    };
    let chord = if is_mac() {
        mods.cmd && !mods.ctrl && !mods.alt
    } else {
        mods.ctrl && mods.alt && !mods.cmd
    };
    chord.then_some(direction)
}

/// `PaneTerminal.tsx` find chord: `(meta && !ctrl && !alt && f) ||
/// (ctrl && shift && !alt && !meta && f)`. The first branch leaves
/// shift unconstrained (⌘⇧F fires), the second requires it — matching
/// the DOM predicate exactly. Fires only for the focused pane's
/// surface; the terminal view claims it before the pane sees it.
pub fn find_chord(key: KeyCode, mods: &Mods) -> bool {
    if key != KeyCode::Char('f') || mods.alt {
        return false;
    }
    (mods.cmd && !mods.ctrl) || (mods.ctrl && mods.shift && !mods.cmd)
}

/* ---------------------------- hints --------------------------------- */

/// Display hint for the sidebar chord — `⌘B` on macOS, none elsewhere
/// (the binding does not exist off-macOS).
pub fn sidebar_hint() -> Option<&'static str> {
    if is_mac() {
        Some("⌘B")
    } else {
        None
    }
}

/// Right-aligned palette hint for a pane-focus direction
/// (`paneFocusShortcut` in `CommandMenu.tsx`): `⌘←` on macOS,
/// `Ctrl+Alt+←` elsewhere.
pub fn pane_focus_hint(direction: &str) -> String {
    let arrow = match direction {
        "left" => "←",
        "right" => "→",
        "up" => "↑",
        "down" => "↓",
        _ => "",
    };
    if is_mac() {
        format!("⌘{arrow}")
    } else {
        format!("Ctrl+Alt+{arrow}")
    }
}

/// Display hint for the find chord — `⌘F` on macOS, `Ctrl+Shift+F`
/// elsewhere (the `find_hint()` port; both chords work on every
/// platform, the label names the platform-primary one).
pub fn find_hint() -> &'static str {
    if is_mac() {
        "⌘F"
    } else {
        "Ctrl+Shift+F"
    }
}

/// Display hint for the help chord — `⌘/` on macOS, `Ctrl+/` elsewhere.
pub fn help_hint() -> &'static str {
    if is_mac() {
        "⌘/"
    } else {
        "Ctrl+/"
    }
}

/* --------------------- cpui::Shortcut bindings ----------------------- */

/// `ui.shortcut_pressed` candidates for the palette chord. `mod` in
/// cpui is Command on Apple, Ctrl elsewhere; the second entry covers
/// the "other" modifier the DOM `metaKey || ctrlKey` accepts (Ctrl+K on
/// macOS, and — where representable — the non-mod half off-Apple).
pub fn palette_shortcuts() -> [Shortcut; 2] {
    [Shortcut::command('k'), Shortcut::new('k').ctrl()]
}

/// `ui.shortcut_pressed` candidate for the sidebar chord — `cmd+b`,
/// which only fires on Apple platforms (cpui never sets `cmd`
/// elsewhere), reproducing the DOM `metaKey` gate.
pub fn sidebar_shortcut() -> Shortcut {
    Shortcut {
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
        key: KeyCode::Char('b'),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dom(meta: bool, ctrl: bool, alt: bool, shift: bool) -> DomMods {
        DomMods {
            meta,
            ctrl,
            alt,
            shift,
        }
    }

    fn cpui_mods(cmd: bool, ctrl: bool, alt: bool, shift: bool) -> Mods {
        Mods {
            cmd,
            ctrl,
            alt,
            shift,
        }
    }

    #[test]
    fn match_is_case_insensitive_on_key() {
        let spec = ShortcutSpec::mod_key("k");
        let m = if is_mac() {
            dom(true, false, false, false)
        } else {
            dom(false, true, false, false)
        };
        assert!(matches(&spec, "K", &m));
        assert!(matches(&spec, "k", &m));
    }

    #[test]
    fn unspecified_modifiers_are_unconstrained() {
        let spec = ShortcutSpec {
            key: "x",
            modifier: None,
            shift: None,
            alt: None,
        };
        assert!(matches(&spec, "x", &DomMods::default()));
        assert!(matches(&spec, "x", &dom(true, true, true, true)));
    }

    #[test]
    fn specified_modifiers_must_equal() {
        let spec = ShortcutSpec {
            key: "s",
            modifier: Some(true),
            shift: Some(false),
            alt: None,
        };
        let good = if is_mac() {
            dom(true, false, false, false)
        } else {
            dom(false, true, false, false)
        };
        assert!(matches(&spec, "s", &good));
        assert!(!matches(
            &spec,
            "s",
            &DomMods {
                shift: true,
                ..good
            }
        ));
        assert!(!matches(&spec, "S ", &good));
    }

    #[test]
    fn editable_target_only_text_entry() {
        assert!(is_editable_target(FocusTarget::EditableText));
        assert!(!is_editable_target(FocusTarget::Terminal));
        assert!(!is_editable_target(FocusTarget::Other));
    }

    #[test]
    fn palette_chord_accepts_meta_or_ctrl_everywhere() {
        assert!(palette_chord(
            KeyCode::Char('k'),
            &cpui_mods(false, true, false, false)
        ));
        assert!(palette_chord(
            KeyCode::Char('k'),
            &cpui_mods(true, false, false, false)
        ));
        assert!(!palette_chord(KeyCode::Char('k'), &Mods::default()));
        assert!(!palette_chord(
            KeyCode::Char('j'),
            &cpui_mods(true, false, false, false)
        ));
        // alt alone is not the chord; alt does not veto it either.
        assert!(!palette_chord(
            KeyCode::Char('k'),
            &cpui_mods(false, false, true, false)
        ));
        assert!(palette_chord(
            KeyCode::Char('k'),
            &cpui_mods(true, false, true, false)
        ));
    }

    #[test]
    fn help_chord_follows_mod_rule() {
        let slash = KeyCode::Char('/');
        if is_mac() {
            assert!(help_chord(slash, &cpui_mods(true, false, false, false)));
            assert!(!help_chord(slash, &cpui_mods(false, true, false, false)));
        } else {
            assert!(help_chord(slash, &cpui_mods(false, true, false, false)));
            assert!(!help_chord(slash, &cpui_mods(true, false, false, false)));
        }
        // alt vetoes everywhere; wrong key and bare slash never match.
        assert!(!help_chord(slash, &cpui_mods(true, false, true, false)));
        assert!(!help_chord(KeyCode::Char('?'), &cpui_mods(true, false, false, false)));
        assert!(!help_chord(slash, &Mods::default()));
    }

    #[test]
    fn help_hint_matches_platform() {
        assert_eq!(help_hint(), if is_mac() { "⌘/" } else { "Ctrl+/" });
    }

    #[test]
    fn sidebar_chord_is_meta_only() {
        assert!(sidebar_chord(
            KeyCode::Char('b'),
            &cpui_mods(true, false, false, false)
        ));
        assert!(!sidebar_chord(
            KeyCode::Char('b'),
            &cpui_mods(false, true, false, false)
        ));
        assert!(!sidebar_chord(KeyCode::Char('b'), &Mods::default()));
    }

    #[test]
    fn pane_focus_chord_matches_platform_rule() {
        let left = KeyCode::Named(Key::Left);
        if is_mac() {
            assert_eq!(
                pane_focus_chord(left, &cpui_mods(true, false, false, false)),
                Some("left")
            );
            // ctrl or alt held vetoes on macOS.
            assert_eq!(
                pane_focus_chord(left, &cpui_mods(true, true, false, false)),
                None
            );
            assert_eq!(
                pane_focus_chord(left, &cpui_mods(true, false, true, false)),
                None
            );
        } else {
            assert_eq!(
                pane_focus_chord(left, &cpui_mods(false, true, true, false)),
                Some("left")
            );
            assert_eq!(
                pane_focus_chord(left, &cpui_mods(false, true, false, false)),
                None
            );
            assert_eq!(
                pane_focus_chord(left, &cpui_mods(false, true, true, true)),
                Some("left")
            );
        }
        // Non-arrow keys and bare arrows never match.
        assert_eq!(
            pane_focus_chord(KeyCode::Char('f'), &cpui_mods(true, false, false, false)),
            None
        );
        assert_eq!(pane_focus_chord(left, &Mods::default()), None);
    }

    #[test]
    fn find_chord_matches_ts_predicate() {
        let f = KeyCode::Char('f');
        // meta+f — shift unconstrained in this branch (⌘⇧F included)
        assert!(find_chord(f, &cpui_mods(true, false, false, false)));
        assert!(find_chord(f, &cpui_mods(true, false, false, true)));
        // ctrl+shift+f
        assert!(find_chord(f, &cpui_mods(false, true, false, true)));
        // rejections: alt held, ctrl without shift, ctrl+meta together,
        // plain f, wrong key
        assert!(!find_chord(f, &cpui_mods(true, false, true, false)));
        assert!(!find_chord(f, &cpui_mods(false, true, false, false)));
        assert!(!find_chord(f, &cpui_mods(true, true, false, false)));
        assert!(!find_chord(f, &Mods::default()));
        assert!(!find_chord(
            KeyCode::Char('g'),
            &cpui_mods(true, false, false, false)
        ));
    }

    #[test]
    fn hints_match_platform() {
        assert_eq!(sidebar_hint().is_some(), is_mac());
        assert_eq!(
            pane_focus_hint("left"),
            if is_mac() { "⌘←" } else { "Ctrl+Alt+←" }
        );
        assert_eq!(
            pane_focus_hint("bogus"),
            if is_mac() { "⌘" } else { "Ctrl+Alt+" }
        );
    }
}
