//! Keyboard-shortcut model (issue #645) — port of `src/lib/prefs/shortcuts.ts`
//! plus the shell bindings that consume it (`src/App.tsx` ⌘K,
//! `src/AppShell.tsx` ⌘B).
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
//! - "IME/composition keys never trigger shortcuts" (capability
//!   `ui.shortcuts`): gpui does not surface a composition flag on
//!   `KeyDownEvent`, but every binding here requires an explicit
//!   modifier chord, so unmodified IME input cannot match. Documented
//!   residual: a *modified* keystroke produced by an IME would still
//!   match — same exposure the DOM handler has.
//!
//! "Unbound keys pass to terminal": the view only acts on declared
//! chords; everything else falls through to the focused surface.

/// Modifier state at the moment a key went down. Field names mirror
/// `gpui::platform::keystroke::Modifiers`; kept gpui-free so the
/// matching rules are unit-testable without a window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    /// Ctrl (gpui `control`).
    pub control: bool,
    /// Alt/Option (gpui `alt`).
    pub alt: bool,
    /// Shift (gpui `shift`).
    pub shift: bool,
    /// Platform modifier: Cmd on macOS, Win/Super elsewhere
    /// (gpui `platform`).
    pub platform: bool,
}

impl Mods {
    /// No modifiers held.
    pub const NONE: Mods = Mods {
        control: false,
        alt: false,
        shift: false,
        platform: false,
    };

    /// Project a gpui `Modifiers` value.
    pub fn from_gpui(m: &gpui::Modifiers) -> Self {
        Mods {
            control: m.control,
            alt: m.alt,
            shift: m.shift,
            platform: m.platform,
        }
    }
}

/// `isMacPlatform()` — the `mod` rule is compile-time per target, same
/// as the TS navigator check being effectively per-OS.
pub fn is_mac() -> bool {
    cfg!(target_os = "macos")
}

/// `modKey(event)`: Meta on macOS, Ctrl elsewhere.
pub fn mod_active(mods: &Mods) -> bool {
    if is_mac() {
        mods.platform
    } else {
        mods.control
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
pub fn matches(spec: &ShortcutSpec, key: &str, mods: &Mods) -> bool {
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
/// `modKey` rule: Ctrl+K works on macOS and Cmd+K works elsewhere in
/// the TS client.
pub fn palette_chord(key: &str, mods: &Mods) -> bool {
    key.eq_ignore_ascii_case("k") && (mods.control || mods.platform)
}

/// `App.tsx` help chord (issue #1287): `mod && !alt && key === "/"`
/// toggles the keyboard-shortcut help overlay. Unlike the palette
/// chord this follows the `modKey` rule — Meta on macOS, Ctrl
/// elsewhere — matching the TS `isMacPlatform() ? metaKey : ctrlKey`
/// predicate.
pub fn help_chord(key: &str, mods: &Mods) -> bool {
    key == "/" && mod_active(mods) && !mods.alt
}

/// Display hint for the help chord — `⌘/` on macOS, `Ctrl+/` elsewhere.
pub fn help_hint() -> &'static str {
    if is_mac() {
        "⌘/"
    } else {
        "Ctrl+/"
    }
}

/// `AppShell.tsx` sidebar chord: `metaKey && key === "b"`, registered
/// unconditionally but Meta only exists on macOS in practice — the
/// palette advertises `⌘B` only on macOS (`isMacPlatform()` gate).
/// [`matches`] with [`mod_active`] reproduces both halves: on
/// non-macOS `mod_active` reads Ctrl, which the TS handler's
/// `metaKey` check would reject — so callers must also gate on
/// [`is_mac`], exactly like the TS `shortcut:` hint does.
///
/// `alt`/`shift` are pinned `false` so the chord stays distinct from
/// [`SHORTCUT_RIGHT_PANEL`] (`mod+alt+b`, issue #636): T3 resolves
/// keybindings on the exact modifier set, so ⌥⌘B must not also fire
/// `sidebar.toggle`.
pub const SHORTCUT_SIDEBAR: ShortcutSpec = ShortcutSpec {
    key: "b",
    modifier: Some(true),
    shift: Some(false),
    alt: Some(false),
};

/// T3 `rightPanel.toggle` default binding — `mod+alt+b` (⌥⌘B on
/// macOS, Ctrl+Alt+B elsewhere; `apps/server` default keybindings in
/// t3code). Unlike the sidebar chord this one is platform-agnostic:
/// `mod` resolves through [`mod_active`] on every OS, so no
/// [`is_mac`] gate is needed (issue #636). The GPUI host's docked
/// right panel is currently the Plugins panel (#668); the chord
/// toggles its visibility like T3's `isOpen` flip.
pub const SHORTCUT_RIGHT_PANEL: ShortcutSpec = ShortcutSpec {
    key: "b",
    modifier: Some(true),
    shift: Some(false),
    alt: Some(true),
};

/// Pane find chord (issue #750) — the `PaneTerminal.tsx` `onFindKey`
/// predicate, platform-agnostic like the DOM handler (it does NOT use
/// the `modKey` rule): `meta+f` without ctrl/alt, or `ctrl+shift+f`
/// without meta/alt. Both halves match on every OS — ⌘⇧F also fires
/// the meta branch since shift is unconstrained there, and ⌃⇧F works
/// on macOS too. The terminal view swallows the keystroke
/// (`terminal_view::gpui_input::is_find_chord` — keep the two in
/// sync); this predicate decides which focused pane the shell opens
/// the find bar for.
pub fn find_chord(key: &str, mods: &Mods) -> bool {
    if !key.eq_ignore_ascii_case("f") || mods.alt {
        return false;
    }
    (mods.platform && !mods.control) || (mods.control && mods.shift && !mods.platform)
}

/// Display hint for the find chord — `⌘F` on macOS, `Ctrl+Shift+F`
/// elsewhere. Both chords actually work on every platform; the label
/// just names the platform-primary one.
pub fn find_hint() -> &'static str {
    if is_mac() {
        "⌘F"
    } else {
        "Ctrl+Shift+F"
    }
}

/// Right-aligned palette hint for a pane-focus direction
/// (`paneFocusShortcut` in `CommandMenu.tsx`): `⌘←` on macOS,
/// `Ctrl+Alt+←` elsewhere.
pub fn pane_focus_hint(direction: &str, is_mac: bool) -> String {
    let arrow = match direction {
        "left" => "←",
        "right" => "→",
        "up" => "↑",
        "down" => "↓",
        _ => "",
    };
    if is_mac {
        format!("⌘{arrow}")
    } else {
        format!("Ctrl+Alt+{arrow}")
    }
}

/// Display hint for the sidebar chord — `⌘B` on macOS, none elsewhere
/// (the binding does not exist off-macOS).
pub fn sidebar_hint() -> Option<&'static str> {
    if is_mac() {
        Some("⌘B")
    } else {
        None
    }
}

/// Display hint for the right-panel chord — `⌥⌘B` on macOS,
/// `Ctrl+Alt+B` elsewhere. Unlike [`sidebar_hint`] the binding exists
/// on every platform, so this always returns a label.
pub fn right_panel_hint() -> &'static str {
    if is_mac() {
        "⌥⌘B"
    } else {
        "Ctrl+Alt+B"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(control: bool, alt: bool, shift: bool, platform: bool) -> Mods {
        Mods {
            control,
            alt,
            shift,
            platform,
        }
    }

    #[test]
    fn match_is_case_insensitive_on_key() {
        let spec = ShortcutSpec::mod_key("k");
        // mod_active depends on host OS; satisfy it via the platform bit
        // on macOS or the control bit elsewhere.
        let m = if is_mac() {
            mods(false, false, false, true)
        } else {
            mods(true, false, false, false)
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
        assert!(matches(&spec, "x", &Mods::NONE));
        assert!(matches(&spec, "x", &mods(true, true, true, true)));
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
            mods(false, false, false, true)
        } else {
            mods(true, false, false, false)
        };
        assert!(matches(&spec, "s", &good));
        // shift held -> spec.shift = Some(false) fails.
        let shifted = Mods {
            shift: true,
            ..good
        };
        assert!(!matches(&spec, "s", &shifted));
        // wrong key never matches.
        assert!(!matches(&spec, "S ", &good));
    }

    #[test]
    fn palette_chord_accepts_meta_or_ctrl_everywhere() {
        assert!(palette_chord("k", &mods(true, false, false, false)));
        assert!(palette_chord("k", &mods(false, false, false, true)));
        assert!(palette_chord("K", &mods(true, false, false, true)));
        assert!(!palette_chord("k", &Mods::NONE));
        assert!(!palette_chord("j", &mods(true, false, false, false)));
        // alt alone is not the chord.
        assert!(!palette_chord("k", &mods(false, true, false, false)));
    }

    #[test]
    fn help_chord_follows_mod_rule() {
        assert!(help_chord("/", &mods(false, false, false, true)) == is_mac());
        assert!(help_chord("/", &mods(true, false, false, false)) == !is_mac());
        // alt vetoes; the other mod does not substitute for `mod`.
        assert!(!help_chord("/", &mods(true, true, false, true)));
        assert!(!help_chord("/", &mods(false, false, false, false)));
        assert!(!help_chord("?", &mods(true, false, false, true)));
    }

    #[test]
    fn help_hint_matches_platform() {
        assert_eq!(help_hint(), if is_mac() { "⌘/" } else { "Ctrl+/" });
    }

    #[test]
    fn pane_focus_hint_matches_ts_format() {
        assert_eq!(pane_focus_hint("left", true), "⌘←");
        assert_eq!(pane_focus_hint("down", false), "Ctrl+Alt+↓");
        assert_eq!(pane_focus_hint("bogus", true), "⌘");
    }

    #[test]
    fn sidebar_hint_is_macos_only() {
        assert_eq!(sidebar_hint().is_some(), is_mac());
    }

    #[test]
    fn right_panel_chord_is_mod_alt_b() {
        // mod = platform on macOS, control elsewhere; alt required,
        // shift rejected — the T3 `mod+alt+b` default.
        let m = if is_mac() {
            mods(false, true, false, true)
        } else {
            mods(true, true, false, false)
        };
        assert!(matches(&SHORTCUT_RIGHT_PANEL, "b", &m));
        assert!(matches(&SHORTCUT_RIGHT_PANEL, "B", &m));
        // Bare mod+b is the sidebar chord, not the panel chord.
        let bare = Mods { alt: false, ..m };
        assert!(!matches(&SHORTCUT_RIGHT_PANEL, "b", &bare));
        // Shift held -> not the default binding.
        let shifted = Mods { shift: true, ..m };
        assert!(!matches(&SHORTCUT_RIGHT_PANEL, "b", &shifted));
    }

    #[test]
    fn sidebar_and_panel_chords_are_mutually_exclusive() {
        let panel = if is_mac() {
            mods(false, true, false, true)
        } else {
            mods(true, true, false, false)
        };
        assert!(!matches(&SHORTCUT_SIDEBAR, "b", &panel));
        let sidebar = if is_mac() {
            mods(false, false, false, true)
        } else {
            mods(true, false, false, false)
        };
        assert!(matches(&SHORTCUT_SIDEBAR, "b", &sidebar));
        assert!(!matches(&SHORTCUT_RIGHT_PANEL, "b", &sidebar));
    }

    #[test]
    fn find_chord_matches_ts_predicate() {
        let chord = |control: bool, alt: bool, shift: bool, platform: bool| {
            mods(control, alt, shift, platform)
        };
        // meta+f — shift unconstrained in this branch (⌘⇧F included)
        assert!(find_chord("f", &chord(false, false, false, true)));
        assert!(find_chord("F", &chord(false, false, true, true)));
        // ctrl+shift+f
        assert!(find_chord("f", &chord(true, false, true, false)));
        // rejections: alt held, ctrl without shift, ctrl+meta together,
        // plain f, wrong key
        assert!(!find_chord("f", &chord(false, true, false, true)));
        assert!(!find_chord("f", &chord(true, false, false, false)));
        assert!(!find_chord("f", &chord(true, false, false, true)));
        assert!(!find_chord("f", &Mods::NONE));
        assert!(!find_chord("g", &chord(false, false, false, true)));
    }

    #[test]
    fn find_hint_matches_platform() {
        assert_eq!(
            find_hint(),
            if is_mac() { "⌘F" } else { "Ctrl+Shift+F" }
        );
    }

    #[test]
    fn right_panel_hint_matches_platform() {
        assert_eq!(
            right_panel_hint(),
            if is_mac() { "⌥⌘B" } else { "Ctrl+Alt+B" }
        );
    }
}
