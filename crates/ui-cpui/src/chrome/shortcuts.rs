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

use cpui::{Key, KeyCode, Mods};

/// `isMacPlatform()` — the `mod` rule is compile-time per target, same
/// as the TS navigator check being effectively per-OS.
pub fn is_mac() -> bool {
    cfg!(target_os = "macos")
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

/* ------------------------- shell bindings ----------------------------
 *
 * Every chord below resolves through the canonical
 * `shared/keybinds.json` registry (the `keybinds` crate — the same
 * file `src/lib/keybinds.ts` and the herdr-ui leg consume), so
 * dispatch and the help overlay can never diverge (issues
 * #1287/#1278/#1279). The predicates keep their historical
 * names/signatures; only the source of truth moved.
 */

/// This leg's registry id — `legs` in the JSON gates which actions
/// exist here.
const LEG: &str = "ui-cpui";

/// Project cpui's pressed-modifier set onto the registry's DOM
/// `metaKey` view. `cmd` only exists on Apple platforms, matching the
/// DOM `metaKey` there; off-Apple the DOM `metaKey` (Super) has no
/// cpui representation and stays false — the documented residual.
fn registry_mods(mods: &Mods) -> keybinds::KeyMods {
    keybinds::KeyMods {
        meta: mods.cmd,
        ctrl: mods.ctrl,
        alt: mods.alt,
        shift: mods.shift,
    }
}

/// Normalize a [`KeyCode`] to the DOM `event.key` spelling the
/// registry declares (`Named(Left)` -> `"ArrowLeft"`, …). `Char` is
/// already the unshifted lowercase char — matching is
/// case-insensitive. Returns `None` for keys with no DOM spelling
/// (pure editing actions never reach `KeyCode` anyway).
fn registry_key(key: KeyCode) -> Option<String> {
    Some(match key {
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Named(named) => match named {
            Key::Left => "ArrowLeft",
            Key::Right => "ArrowRight",
            Key::Up => "ArrowUp",
            Key::Down => "ArrowDown",
            Key::Enter => "Enter",
            Key::Escape => "Escape",
            Key::Backspace => "Backspace",
            Key::Tab => "Tab",
            Key::Delete => "Delete",
            Key::Home => "Home",
            Key::End => "End",
            Key::PageUp => "PageUp",
            Key::PageDown => "PageDown",
            Key::Space => " ",
            _ => return None,
        }
        .to_string(),
    })
}

/// `matchShortcut`-style lookup for one action in a dispatch context.
pub(crate) fn action_matches(action_id: &str, context: &str, key: KeyCode, mods: &Mods) -> bool {
    registry_key(key).is_some_and(|key| {
        keybinds::effective_matches_action(action_id, &key, registry_mods(mods), context, LEG)
    })
}

/// `App.tsx` global chord: `(metaKey || ctrlKey) && key === "k"` —
/// toggles the command palette on every platform. Deliberately NOT the
/// `modKey` rule: Ctrl+K works on macOS and Cmd/Meta+K works elsewhere
/// in the TS client (registry `ctrlOrMeta`). Shift/alt are
/// unconstrained, exactly like the DOM predicate, so ⌥⌘K also toggles.
pub fn palette_chord(key: KeyCode, mods: &Mods) -> bool {
    action_matches("app.palette", "global", key, mods)
}

/// `App.tsx` help chord (issue #1287): `mod && !alt && key === "/"`
/// toggles the keyboard-shortcut help overlay — the registry
/// `app.help` binding.
pub fn help_chord(key: KeyCode, mods: &Mods) -> bool {
    action_matches("app.help", "global", key, mods)
}

/// Display hint for the help chord — `⌘/` on macOS, `Ctrl+/` elsewhere.
pub fn help_hint() -> Option<String> {
    keybinds::effective_action_hint("app.help", LEG)
}

/// `AppShell.tsx` sidebar chord — registry `app.sidebar` (`⌘B`,
/// macOS-only via the trigger's `os` gate; `alt`/`shift` pinned so
/// ⌥⌘B stays free on legs that bind the right panel).
pub fn sidebar_chord(key: KeyCode, mods: &Mods) -> bool {
    action_matches("app.sidebar", "global", key, mods)
}

/// Display hint for the sidebar chord — `⌘B` on macOS, none elsewhere
/// (the binding does not exist off-macOS).
pub fn sidebar_hint() -> Option<String> {
    keybinds::effective_action_hint("app.sidebar", LEG)
}

pub(crate) fn sidebar_search_chord(key: KeyCode, mods: &Mods, target: FocusTarget) -> bool {
    target == FocusTarget::Other && action_matches("sidebar.search", "shell", key, mods)
}

/// `SettingsModal.tsx` `/` chord — registry `settings.search`
/// (`/` with no modifiers, context `settings`; issue #1605). Only
/// meaningful while the settings route is open; the caller owns the
/// editable/overlay guards and the route check.
pub(crate) fn settings_search_chord(key: KeyCode, mods: &Mods) -> bool {
    action_matches("settings.search", "settings", key, mods)
}

pub(crate) fn sidebar_search_hint() -> Option<String> {
    keybinds::effective_action_hint("sidebar.search", LEG)
}

/// `WorkspaceCanvas.tsx` pane-focus chord — registry
/// `pane.focus_direction` (`keyArgs` maps the arrow keys to the
/// `direction` argument). Returns the direction for arrow keys,
/// `None` for everything else — callers still owe the editable-target
/// and overlay guards ([`is_editable_target`], dialog/menu/palette
/// checks) before dispatching.
pub fn pane_focus_chord(key: KeyCode, mods: &Mods) -> Option<&'static str> {
    let key = registry_key(key)?;
    let m = keybinds::effective_match_keybind(&key, registry_mods(mods), "canvas", LEG)?;
    if m.action_id != "pane.focus_direction" {
        return None;
    }
    match m.arg.as_deref() {
        Some("left") => Some("left"),
        Some("right") => Some("right"),
        Some("up") => Some("up"),
        Some("down") => Some("down"),
        _ => None,
    }
}

/// `WorkspaceCanvas.tsx` pane-resize chord — registry `pane.resize`
/// (`keyArgs` maps the arrow keys to the `direction` argument, issue
/// #1264). Same editable-target/overlay guard contract as
/// [`pane_focus_chord`].
pub fn pane_resize_chord(key: KeyCode, mods: &Mods) -> Option<&'static str> {
    let key = registry_key(key)?;
    let m = keybinds::effective_match_keybind(&key, registry_mods(mods), "canvas", LEG)?;
    if m.action_id != "pane.resize" {
        return None;
    }
    match m.arg.as_deref() {
        Some("left") => Some("left"),
        Some("right") => Some("right"),
        Some("up") => Some("up"),
        Some("down") => Some("down"),
        _ => None,
    }
}

/// `WorkspaceCanvas.tsx`/`CommandMenu.tsx` pane-equalize chord —
/// registry `pane.equalize` (`=` with ⌃⌘ on macOS, Ctrl+Alt elsewhere;
/// issue #1264). Same editable-target/overlay guard contract as
/// [`pane_focus_chord`].
pub fn pane_equalize_chord(key: KeyCode, mods: &Mods) -> bool {
    action_matches("pane.equalize", "canvas", key, mods)
}

/// Display hint for the equalize chord — registry `pane.equalize`
/// (`⌃⌘=` on macOS, `Ctrl+Alt+=` elsewhere).
pub fn pane_equalize_hint() -> Option<String> {
    keybinds::effective_action_hint("pane.equalize", LEG)
}

/// Registry `global`-context chord lookup for the tab/pane workspace
/// actions (issue #1278 — Ghostty-parity `new_tab`/`close_tab`/
/// `next_tab`/`goto_tab`/`new_split`/`close_surface`/`goto_split`/
/// `toggle_split_zoom`). Returns the first registry match; the app
/// dispatch in `product.rs` switches on `action_id` and ignores ids
/// owned by the dedicated predicates above. `keyArgs` actions
/// (`tab.goto`, `pane.cycle`) carry their argument in
/// [`keybinds::KeybindMatch::arg`].
pub fn app_chord(key: KeyCode, mods: &Mods) -> Option<keybinds::KeybindMatch> {
    let key = registry_key(key)?;
    keybinds::match_keybind(&key, registry_mods(mods), "global", LEG)
}

/// `WorkspaceCanvas.tsx` last-pane chord (issue #1286) — registry
/// `pane.last` (`mod`+Backquote; `mod` resolves Meta on macOS, Ctrl
/// elsewhere, shift/alt unconstrained exactly like the DOM spec).
/// Returns true only for the chord; callers still owe the
/// editable-target and overlay guards before dispatching, and the
/// no-op fall-through when no previous pane exists.
pub fn last_pane_chord(key: KeyCode, mods: &Mods) -> bool {
    action_matches("pane.last", "canvas", key, mods)
}

/// Display hint for the last-pane chord — registry `pane.last`
/// (`⌘`` on macOS, `Ctrl+`` elsewhere; `lastPaneShortcut` in
/// `CommandMenu.tsx`).
pub fn last_pane_hint() -> Option<String> {
    keybinds::effective_action_hint("pane.last", LEG)
}

/// `PaneTerminal.tsx` find chord — registry `pane.find` (`⌘F` /
/// `Ctrl+Shift+F`). Fires only for the focused pane's surface; the
/// terminal view claims it before the pane sees it.
pub fn find_chord(key: KeyCode, mods: &Mods) -> bool {
    action_matches("pane.find", "pane", key, mods)
}

/// Display hint for the find chord — `⌘F` on macOS, `Ctrl+Shift+F`
/// elsewhere (the `find_hint()` port; both chords work on every
/// platform, the label names the platform-primary one).
pub fn find_hint() -> Option<String> {
    keybinds::effective_action_hint("pane.find", LEG)
}

/// Right-aligned palette hint for a pane-focus direction
/// (`paneFocusShortcut` in `CommandMenu.tsx`): `⌘←` on macOS,
/// `Ctrl+Alt+←` elsewhere. The registry stores one hint per binding
/// (all four arrows), so the per-direction label stays a formatter —
/// the chord itself is registry-dispatched.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn cpui_mods(cmd: bool, ctrl: bool, alt: bool, shift: bool) -> Mods {
        Mods {
            cmd,
            ctrl,
            alt,
            shift,
        }
    }

    #[test]
    fn palette_chord_accepts_meta_or_ctrl_everywhere() {
        assert!(palette_chord(KeyCode::Char('k'), &cpui_mods(true, false, false, false)));
        assert!(palette_chord(KeyCode::Char('k'), &cpui_mods(false, true, false, false)));
        assert!(palette_chord(KeyCode::Char('k'), &cpui_mods(true, false, true, false)));
        assert!(!palette_chord(KeyCode::Char('k'), &Mods::default()));
        assert!(!palette_chord(KeyCode::Char('j'), &cpui_mods(true, false, false, false)));
        assert!(!palette_chord(KeyCode::Char('k'), &cpui_mods(false, false, true, false)));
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
        assert_eq!(
            help_hint().as_deref(),
            Some(if is_mac() { "⌘/" } else { "Ctrl+/" })
        );
    }

    #[test]
    fn sidebar_chord_is_meta_only() {
        // macOS-only through the registry `os` gate.
        assert_eq!(
            sidebar_chord(KeyCode::Char('b'), &cpui_mods(true, false, false, false)),
            is_mac()
        );
        if is_mac() {
            assert!(!sidebar_chord(
                KeyCode::Char('b'),
                &cpui_mods(false, true, false, false)
            ));
            assert!(!sidebar_chord(KeyCode::Char('b'), &Mods::default()));
        }
    }

    #[test]
    fn pane_focus_chord_matches_platform_rule() {
        let left = KeyCode::Named(Key::Left);
        if is_mac() {
            assert_eq!(
                pane_focus_chord(left, &cpui_mods(true, false, false, false)),
                Some("left")
            );
            // ⌘⌥+Arrow is the registry's second macOS trigger
            // (`goto_split` parity, issue #1278) — it resolves too.
            assert_eq!(
                pane_focus_chord(left, &cpui_mods(true, false, true, false)),
                Some("left")
            );
            // ctrl still vetoes both macOS triggers.
            assert_eq!(
                pane_focus_chord(left, &cpui_mods(true, true, false, false)),
                None
            );
            assert_eq!(
                pane_focus_chord(left, &cpui_mods(true, true, true, false)),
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
            // shift is unconstrained — but Ctrl+Alt+Shift+Arrow is the
            // `pane.resize` chord (issue #1264), which precedes
            // `pane.focus_direction` in registry order and claims it.
            assert_eq!(
                pane_focus_chord(left, &cpui_mods(false, true, true, true)),
                None
            );
        }
        assert_eq!(pane_focus_chord(KeyCode::Char('x'), &cpui_mods(true, false, false, false)), None);
        assert_eq!(pane_focus_chord(KeyCode::Named(Key::Enter), &cpui_mods(true, false, false, false)), None);
    }

    #[test]
    fn pane_resize_chord_matches_platform_rule() {
        let right = KeyCode::Named(Key::Right);
        if is_mac() {
            // ⌃⌘⇧+Arrow — Ghostty's secondary resize_split binding;
            // plain ⌃⌘+Arrow stays clear of Mission Control.
            assert_eq!(
                pane_resize_chord(right, &cpui_mods(true, true, false, true)),
                Some("right")
            );
            assert_eq!(
                pane_resize_chord(KeyCode::Named(Key::Left), &cpui_mods(true, true, false, true)),
                Some("left")
            );
            // Missing any of meta/ctrl/shift falls through to focus or
            // nothing — resize never fires partially.
            assert_eq!(
                pane_resize_chord(right, &cpui_mods(true, false, false, true)),
                None
            );
            assert_eq!(
                pane_resize_chord(right, &cpui_mods(true, true, false, false)),
                None
            );
        } else {
            assert_eq!(
                pane_resize_chord(right, &cpui_mods(false, true, true, true)),
                Some("right")
            );
            assert_eq!(
                pane_resize_chord(right, &cpui_mods(false, true, true, false)),
                None
            );
        }
        assert_eq!(pane_resize_chord(KeyCode::Char('x'), &cpui_mods(true, true, false, true)), None);
    }

    #[test]
    fn pane_equalize_chord_matches_platform_rule() {
        // Registry `pane.equalize` — ⌃⌘= macOS / Ctrl+Alt+= elsewhere
        // (issue #1264).
        let eq = KeyCode::Char('=');
        if is_mac() {
            assert!(pane_equalize_chord(eq, &cpui_mods(true, true, false, false)));
            // Missing ctrl or adding shift falls through.
            assert!(!pane_equalize_chord(eq, &cpui_mods(true, false, false, false)));
            assert!(!pane_equalize_chord(eq, &cpui_mods(true, true, false, true)));
            assert!(!pane_equalize_chord(eq, &cpui_mods(true, true, true, false)));
        } else {
            assert!(pane_equalize_chord(eq, &cpui_mods(false, true, true, false)));
            assert!(!pane_equalize_chord(eq, &cpui_mods(false, true, false, false)));
            assert!(!pane_equalize_chord(eq, &cpui_mods(true, true, true, false)));
        }
        assert!(!pane_equalize_chord(KeyCode::Char('x'), &cpui_mods(true, true, false, false)));
    }

    #[test]
    fn find_chord_matches_ts_predicate() {
        let f = KeyCode::Char('f');
        // meta+f — shift unconstrained in this branch (⌘⇧F included)
        assert!(find_chord(f, &cpui_mods(true, false, false, false)));
        assert!(find_chord(f, &cpui_mods(true, false, false, true)));
        // ctrl+shift+f
        assert!(find_chord(f, &cpui_mods(false, true, false, true)));
        // rejections: alt held, ctrl without shift, both ctrl+meta,
        // plain f, wrong key
        assert!(!find_chord(f, &cpui_mods(true, false, true, false)));
        assert!(!find_chord(f, &cpui_mods(false, true, false, false)));
        assert!(!find_chord(f, &cpui_mods(true, true, false, true)));
        assert!(!find_chord(f, &Mods::default()));
        assert!(!find_chord(KeyCode::Char('g'), &cpui_mods(true, false, false, false)));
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
    fn pane_focus_hint_matches_ts_format() {
        assert_eq!(pane_focus_hint("left"), if is_mac() { "⌘←" } else { "Ctrl+Alt+←" });
        assert_eq!(pane_focus_hint("bogus"), if is_mac() { "⌘" } else { "Ctrl+Alt+" });
    }

    #[test]
    fn registry_key_normalizes_named_keys() {
        assert_eq!(registry_key(KeyCode::Char('k')).as_deref(), Some("k"));
        assert_eq!(registry_key(KeyCode::Named(Key::Left)).as_deref(), Some("ArrowLeft"));
        assert_eq!(registry_key(KeyCode::Named(Key::Enter)).as_deref(), Some("Enter"));
        assert_eq!(registry_key(KeyCode::Named(Key::WordLeft)), None);
    }

    #[test]
    fn app_chord_resolves_registry_tab_pane_actions() {
        // ⌃⇥ is the all-OS `tab.next` binding; the `os: "macos"`
        // triggers only resolve on macOS.
        let m = app_chord(KeyCode::Named(Key::Tab), &cpui_mods(false, true, false, false))
            .expect("ctrl+Tab -> tab.next");
        assert_eq!(m.action_id, "tab.next");
        if !is_mac() {
            return;
        }
        let meta = cpui_mods(true, false, false, false);
        let m = app_chord(KeyCode::Char('d'), &meta).expect("cmd+d -> pane.split_right");
        assert_eq!(m.action_id, "pane.split_right");
        let m = app_chord(KeyCode::Char('w'), &meta).expect("cmd+w -> pane.close");
        assert_eq!(m.action_id, "pane.close");
        // ⌘[/⌘] are UNSHIFTED — pane.cycle keyArgs, distinct from the
        // shifted ⌘⇧[/] tab.previous/next bindings.
        let m = app_chord(KeyCode::Char('['), &meta).expect("cmd+[ -> pane.cycle");
        assert_eq!(m.action_id, "pane.cycle");
        assert_eq!(m.arg.as_deref(), Some("previous"));
        let m = app_chord(KeyCode::Char(']'), &meta).expect("cmd+] -> pane.cycle");
        assert_eq!(m.action_id, "pane.cycle");
        assert_eq!(m.arg.as_deref(), Some("next"));
        let m = app_chord(
            KeyCode::Named(Key::Enter),
            &cpui_mods(true, false, false, true),
        )
        .expect("cmd+shift+enter -> pane.zoom");
        assert_eq!(m.action_id, "pane.zoom");
    }

    #[test]
    fn scrollback_entry_chord_matches_platform_rule() {
        // `pane.scrollback_mode` — ⌘⇧B macOS / Ctrl+Shift+B elsewhere,
        // os-gated triggers: the off-platform chord never matches.
        let b = KeyCode::Char('b');
        if is_mac() {
            assert!(action_matches("pane.scrollback_mode", "pane", b, &cpui_mods(true, false, false, true)));
            assert!(!action_matches("pane.scrollback_mode", "pane", b, &cpui_mods(false, true, false, true)));
            assert!(!action_matches("pane.scrollback_mode", "pane", b, &cpui_mods(true, false, false, false)));
            assert!(!action_matches("pane.scrollback_mode", "pane", b, &cpui_mods(true, false, true, true)));
        } else {
            assert!(action_matches("pane.scrollback_mode", "pane", b, &cpui_mods(false, true, false, true)));
            assert!(!action_matches("pane.scrollback_mode", "pane", b, &cpui_mods(true, false, false, true)));
            assert!(!action_matches("pane.scrollback_mode", "pane", b, &cpui_mods(false, true, false, false)));
        }
        // wrong key and wrong context never enter the mode
        assert!(!action_matches("pane.scrollback_mode", "pane", KeyCode::Char('f'), &cpui_mods(true, false, false, true)));
        assert!(!action_matches("pane.scrollback_mode", "global", b, &cpui_mods(true, false, false, true)));
    }
}
