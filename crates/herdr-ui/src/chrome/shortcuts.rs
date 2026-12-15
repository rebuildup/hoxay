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

/* ------------------------- shell bindings ----------------------------
 *
 * Every chord below resolves through the canonical
 * `shared/keybinds.json` registry (the `keybinds` crate — the same
 * file `src/lib/keybinds.ts` and the ui-cpui leg consume), so dispatch
 * and the help overlay can never diverge (issues #1287/#1278/#1279).
 * The predicates keep their historical names/signatures; only the
 * source of truth moved.
 */

/// This leg's registry id — `legs` in the JSON gates which actions
/// exist here (e.g. `pane.focus_direction` has no GPUI chord).
const LEG: &str = "herdr-ui";

/// Project the shell [`Mods`] onto the registry's DOM `metaKey`
/// view: gpui `platform` is Cmd on macOS and Super/Win elsewhere —
/// the same key DOM `metaKey` reports.
fn registry_mods(mods: &Mods) -> keybinds::KeyMods {
    keybinds::KeyMods {
        meta: mods.platform,
        ctrl: mods.control,
        alt: mods.alt,
        shift: mods.shift,
    }
}

/// Normalize a gpui keystroke key to the DOM `event.key` spelling the
/// registry declares (`"left"` -> `"ArrowLeft"`, …). Char keys pass
/// through — matching is case-insensitive.
fn registry_key(key: &str) -> String {
    match key {
        "left" => "ArrowLeft".to_string(),
        "right" => "ArrowRight".to_string(),
        "up" => "ArrowUp".to_string(),
        "down" => "ArrowDown".to_string(),
        "escape" => "Escape".to_string(),
        "enter" => "Enter".to_string(),
        "backspace" => "Backspace".to_string(),
        "tab" => "Tab".to_string(),
        "delete" => "Delete".to_string(),
        "home" => "Home".to_string(),
        "end" => "End".to_string(),
        "pageup" => "PageUp".to_string(),
        "pagedown" => "PageDown".to_string(),
        _ => key.to_string(),
    }
}

/// `matchShortcut`-style lookup for one action in a dispatch context.
fn action_matches(
    action_id: &str,
    context: &str,
    key: &str,
    mods: &Mods,
) -> bool {
    keybinds::effective_matches_action(
        action_id,
        &registry_key(key),
        registry_mods(mods),
        context,
        LEG,
    )
}

/// `App.tsx` global chord: `(metaKey || ctrlKey) && key === "k"` —
/// toggles the command palette on every platform. Deliberately NOT the
/// `modKey` rule: Ctrl+K works on macOS and Cmd+K works elsewhere in
/// the TS client (registry `ctrlOrMeta`).
pub fn palette_chord(key: &str, mods: &Mods) -> bool {
    action_matches("app.palette", "global", key, mods)
}

/// `App.tsx` help chord (issue #1287): `mod && !alt && key === "/"`
/// toggles the keyboard-shortcut help overlay — the registry
/// `app.help` binding.
pub fn help_chord(key: &str, mods: &Mods) -> bool {
    action_matches("app.help", "global", key, mods)
}

/// Display hint for the help chord — `⌘/` on macOS, `Ctrl+/` elsewhere.
pub fn help_hint() -> Option<String> {
    keybinds::effective_action_hint("app.help", LEG)
}

/// `AppShell.tsx` sidebar chord — registry `app.sidebar` (`⌘B`,
/// macOS-only via the trigger's `os` gate; `alt`/`shift` pinned so
/// ⌥⌘B resolves to `app.right_panel` instead, T3 `rightPanel.toggle`
/// parity, issue #636).
pub fn sidebar_chord(key: &str, mods: &Mods) -> bool {
    action_matches("app.sidebar", "global", key, mods)
}

/// T3 `rightPanel.toggle` default binding — registry `app.right_panel`
/// (`mod+alt+b`: ⌥⌘B on macOS, Ctrl+Alt+B elsewhere). Platform-
/// agnostic like the DOM handler; the GPUI host's docked right panel
/// is currently the Plugins panel (#668).
pub fn right_panel_chord(key: &str, mods: &Mods) -> bool {
    action_matches("app.right_panel", "global", key, mods)
}

/// Last-pane jump chord (issue #1286) — registry `pane.last`
/// (`mod`+Backquote: Meta on macOS, Ctrl elsewhere via the registry's
/// platform-resolved `mod`; shift/alt unconstrained exactly like the
/// DOM spec). The jump itself no-ops when no previous pane exists,
/// matching herdr `LastPane`.
pub fn last_pane_chord(key: &str, mods: &Mods) -> bool {
    action_matches("pane.last", "canvas", key, mods)
}

/// Display hint for the last-pane chord — registry `pane.last`
/// (`⌘`` on macOS, `Ctrl+`` elsewhere; `lastPaneShortcut` in
/// `CommandMenu.tsx`).
pub fn last_pane_hint() -> Option<String> {
    keybinds::effective_action_hint("pane.last", LEG)
}

/// Pane find chord (issue #750) — registry `pane.find`, the
/// `PaneTerminal.tsx` `onFindKey` predicate ported platform-
/// agnostic. The terminal view swallows the keystroke
/// (`terminal_view::gpui_input::is_find_chord` resolves the same
/// registry action); this predicate decides which focused pane the
/// shell opens the find bar for.
pub fn find_chord(key: &str, mods: &Mods) -> bool {
    action_matches("pane.find", "pane", key, mods)
}

/// Display hint for the find chord — `⌘F` on macOS, `Ctrl+Shift+F`
/// elsewhere. Both chords actually work on every platform; the label
/// just names the platform-primary one.
pub fn find_hint() -> Option<String> {
    keybinds::effective_action_hint("pane.find", LEG)
}

/// Settings search chord (issue #753) — registry `settings.search`:
/// bare `/` with ctrl/alt/meta pinned off, only while the settings
/// overlay owns the keyboard.
pub fn settings_search_chord(key: &str, mods: &Mods) -> bool {
    action_matches("settings.search", "settings", key, mods)
}

/// Right-aligned palette hint for a pane-focus direction
/// (`paneFocusShortcut` in `CommandMenu.tsx`): `⌘←` on macOS,
/// `Ctrl+Alt+←` elsewhere. NOTE: the GPUI host has no
/// `pane.focus_direction` shell chord (pane focus moves through
/// palette rows), so this label documents the *intended* binding —
/// the registry `legs` list keeps it out of the help overlay.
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
pub fn sidebar_hint() -> Option<String> {
    keybinds::effective_action_hint("app.sidebar", LEG)
}

/// Display hint for the right-panel chord — `⌥⌘B` on macOS,
/// `Ctrl+Alt+B` elsewhere. Unlike [`sidebar_hint`] the binding exists
/// on every platform, so this always returns a label.
pub fn right_panel_hint() -> Option<String> {
    keybinds::effective_action_hint("app.right_panel", LEG)
}

/// Registry `global`-context chord lookup for the tab/pane workspace
/// actions (issue #1278 — Ghostty-parity `new_tab`/`close_tab`/
/// `next_tab`/`goto_tab`/`new_split`/`close_surface`/`goto_split`/
/// `toggle_split_zoom`). Returns the first registry match; the shell
/// handler switches on `action_id` and ignores ids owned by the
/// dedicated predicates above. `keyArgs` actions (`tab.goto`,
/// `pane.cycle`) carry their argument in [`keybinds::KeybindMatch::arg`].
pub fn app_chord(key: &str, mods: &Mods) -> Option<keybinds::KeybindMatch> {
    keybinds::match_keybind(&registry_key(key), registry_mods(mods), "global", LEG)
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
        assert_eq!(
            help_hint().as_deref(),
            Some(if is_mac() { "⌘/" } else { "Ctrl+/" })
        );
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
        assert!(right_panel_chord("b", &m));
        assert!(right_panel_chord("B", &m));
        // Bare mod+b is the sidebar chord, not the panel chord.
        let bare = Mods { alt: false, ..m };
        assert!(!right_panel_chord("b", &bare));
        // Shift held -> not the default binding.
        let shifted = Mods { shift: true, ..m };
        assert!(!right_panel_chord("b", &shifted));
    }

    #[test]
    fn sidebar_and_panel_chords_are_mutually_exclusive() {
        let panel = if is_mac() {
            mods(false, true, false, true)
        } else {
            mods(true, true, false, false)
        };
        assert!(!sidebar_chord("b", &panel));
        let sidebar = if is_mac() {
            mods(false, false, false, true)
        } else {
            mods(true, false, false, false)
        };
        // The sidebar chord is macOS-only through the registry `os`
        // gate; on other platforms neither chord fires for meta+b.
        assert_eq!(sidebar_chord("b", &sidebar), is_mac());
        assert!(!right_panel_chord("b", &sidebar));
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
        // Derived hint joins every reachable trigger — both chords
        // dispatch on every OS (#1360), so both are advertised.
        assert_eq!(
            find_hint().as_deref(),
            Some(if is_mac() { "⌘F ⌃⇧F" } else { "Meta+F Ctrl+Shift+F" })
        );
    }

    #[test]
    fn right_panel_hint_matches_platform() {
        assert_eq!(
            right_panel_hint().as_deref(),
            Some(if is_mac() { "⌥⌘B" } else { "Ctrl+Alt+B" })
        );
    }

    #[test]
    fn registry_key_normalizes_gpui_arrow_names() {
        assert_eq!(registry_key("left"), "ArrowLeft");
        assert_eq!(registry_key("right"), "ArrowRight");
        assert_eq!(registry_key("up"), "ArrowUp");
        assert_eq!(registry_key("down"), "ArrowDown");
        assert_eq!(registry_key("k"), "k");
        assert_eq!(registry_key("/"), "/");
    }

    #[test]
    fn app_chord_resolves_registry_tab_pane_actions() {
        // The `os: "macos"` triggers only resolve on macOS; ⌃⇥ is the
        // all-OS `tab.next` binding.
        let m = app_chord("tab", &mods(true, false, false, false))
            .expect("ctrl+Tab -> tab.next");
        assert_eq!(m.action_id, "tab.next");
        if !is_mac() {
            return;
        }
        let meta = mods(false, false, false, true);
        let m = app_chord("d", &meta).expect("meta+d -> pane.split_right");
        assert_eq!(m.action_id, "pane.split_right");
        let m = app_chord("w", &meta).expect("meta+w -> pane.close");
        assert_eq!(m.action_id, "pane.close");
        // ⌘[/⌘] are UNSHIFTED — pane.cycle keyArgs, distinct from the
        // shifted ⌘⇧[/] tab.previous/next bindings.
        let m = app_chord("[", &meta).expect("meta+[ -> pane.cycle");
        assert_eq!(m.action_id, "pane.cycle");
        assert_eq!(m.arg.as_deref(), Some("previous"));
        let m = app_chord("]", &meta).expect("meta+] -> pane.cycle");
        assert_eq!(m.action_id, "pane.cycle");
        assert_eq!(m.arg.as_deref(), Some("next"));
        let m = app_chord("enter", &mods(false, false, true, true))
            .expect("meta+shift+enter -> pane.zoom");
        assert_eq!(m.action_id, "pane.zoom");
    }
}
