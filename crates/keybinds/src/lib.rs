//! Canonical effective keybinding registry — Rust port of
//! `src/lib/keybinds.ts` over the same `shared/keybinds.json`.
//!
//! Single source of truth for app-scope chords on every leg
//! (`electron`, `herdr-ui`, `ui-cpui`): dispatch predicates, the
//! help-overlay rows and palette hints all resolve through this
//! module, so the advertised chords are exactly the dispatched ones
//! (issues #1287/#1278/#1279). Terminal-encoder chords live in the
//! surface core (`terminal-surface`), not here.
//!
//! Semantics preserved from the TS implementation:
//!
//! - `mod` is platform-resolved: meta on macOS, ctrl elsewhere.
//! - `ctrlOrMeta` is the palette exception: ctrl OR meta on every
//!   platform.
//! - Absent modifier fields are unconstrained; `os` gates a trigger
//!   to `macos`|`other`.
//! - `keyArgs` maps trigger keys to handler arguments (arrow ->
//!   direction); a trigger without `key` delegates the key set to it.
//! - Actions are declared in precedence order; the first matching
//!   active binding wins. `status != "active"` never matches.
//! - `legs` records where dispatch exists — help rows are filtered
//!   per leg so a chord is never advertised where it cannot fire.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;

const REGISTRY_JSON: &str = include_str!("../../../shared/keybinds.json");

#[derive(Debug, Deserialize)]
struct RegistryFile {
    groups: Vec<Group>,
    actions: Vec<Action>,
}

#[derive(Debug, Deserialize)]
struct Group {
    id: String,
    label: String,
}

#[derive(Debug, Deserialize)]
struct Action {
    id: String,
    label: String,
    group: String,
    keywords: String,
    context: String,
    legs: Vec<String>,
    bindings: Vec<Binding>,
}

#[derive(Debug, Deserialize)]
struct Binding {
    status: String,
    #[serde(default)]
    triggers: Vec<Trigger>,
    #[serde(default, rename = "keyArgs")]
    key_args: HashMap<String, String>,
    #[serde(default)]
    hint: Option<Hint>,
}

#[derive(Debug, Deserialize)]
struct Trigger {
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    os: Option<String>,
    #[serde(default)]
    mods: ModsSpec,
}

#[derive(Debug, Default, Deserialize)]
struct ModsSpec {
    #[serde(default)]
    ctrl: Option<bool>,
    #[serde(default)]
    alt: Option<bool>,
    #[serde(default)]
    shift: Option<bool>,
    #[serde(default)]
    meta: Option<bool>,
    #[serde(default)]
    #[serde(rename = "mod")]
    modifier: Option<bool>,
    #[serde(default)]
    #[serde(rename = "ctrlOrMeta")]
    ctrl_or_meta: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct Hint {
    mac: String,
    other: String,
}

fn registry() -> &'static RegistryFile {
    static REGISTRY: OnceLock<RegistryFile> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        serde_json::from_str(REGISTRY_JSON).expect("shared/keybinds.json must parse")
    })
}

/// `isMacPlatform()` — compile-time per target, same as the TS
/// navigator check being effectively per-OS.
pub fn is_mac() -> bool {
    cfg!(target_os = "macos")
}

/// DOM `KeyboardEvent` modifier view. `meta` is DOM `metaKey` (Cmd on
/// macOS, Win/Super elsewhere); each leg maps its platform event onto
/// this so the spec rules stay platform-neutral.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyMods {
    pub meta: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

fn mods_match(spec: &ModsSpec, mods: &KeyMods) -> bool {
    // `mod` resolves meta on macOS, ctrl elsewhere.
    let resolved_mod = if is_mac() { mods.meta } else { mods.ctrl };
    if let Some(required) = spec.modifier {
        if resolved_mod != required {
            return false;
        }
    }
    if let Some(required) = spec.ctrl_or_meta {
        if (mods.ctrl || mods.meta) != required {
            return false;
        }
    }
    if let Some(required) = spec.ctrl {
        if mods.ctrl != required {
            return false;
        }
    }
    if let Some(required) = spec.alt {
        if mods.alt != required {
            return false;
        }
    }
    if let Some(required) = spec.shift {
        if mods.shift != required {
            return false;
        }
    }
    if let Some(required) = spec.meta {
        if mods.meta != required {
            return false;
        }
    }
    true
}

/// Result of a registry match — the action id plus the `keyArgs`
/// value for the pressed key when the binding declares one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeybindMatch {
    pub action_id: String,
    pub arg: Option<String>,
}

/// `matchKeybind` — resolve a normalized DOM-style `event.key`
/// (e.g. `"k"`, `"/"`, `"ArrowLeft"`) against the registry for one
/// dispatch context and leg. `None` when no active binding matches.
pub fn match_keybind(
    key: &str,
    mods: KeyMods,
    context: &str,
    leg: &str,
) -> Option<KeybindMatch> {
    let os = if is_mac() { "macos" } else { "other" };
    let lowered = key.to_lowercase();
    for action in &registry().actions {
        if !action.legs.iter().any(|l| l == leg) || action.context != context {
            continue;
        }
        for binding in &action.bindings {
            if binding.status != "active" {
                continue;
            }
            for trigger in &binding.triggers {
                if let Some(trigger_os) = &trigger.os {
                    if trigger_os != os {
                        continue;
                    }
                }
                if !mods_match(&trigger.mods, &mods) {
                    continue;
                }
                let arg = if let Some(trigger_key) = &trigger.key {
                    if !trigger_key.eq_ignore_ascii_case(key)
                        && trigger_key.to_lowercase() != lowered
                    {
                        continue;
                    }
                    None
                } else if !binding.key_args.is_empty() {
                    match binding
                        .key_args
                        .get(key)
                        .or_else(|| binding.key_args.get(&lowered))
                    {
                        Some(arg) => Some(arg.clone()),
                        None => continue,
                    }
                } else {
                    continue;
                };
                return Some(KeybindMatch {
                    action_id: action.id.clone(),
                    arg,
                });
            }
        }
    }
    None
}

/// Convenience predicate: true when the keystroke's first registry
/// match in `context` is `action_id` (precedence-aware — a higher
/// precedence action winning means this returns false).
pub fn matches_action(
    action_id: &str,
    key: &str,
    mods: KeyMods,
    context: &str,
    leg: &str,
) -> bool {
    match_keybind(key, mods, context, leg)
        .map(|m| m.action_id == action_id)
        .unwrap_or(false)
}

/// Platform-resolved display hint for an action's first active
/// binding (`⌘K`, `Ctrl+/` …). `None` when the leg cannot reach the
/// action or no binding advertises a chord on this OS.
pub fn action_hint(action_id: &str, leg: &str) -> Option<String> {
    let action = registry()
        .actions
        .iter()
        .find(|a| a.id == action_id && a.legs.iter().any(|l| l == leg))?;
    let hint = action
        .bindings
        .iter()
        .find(|b| b.status == "active")?
        .hint
        .as_ref()?;
    let resolved = if is_mac() { &hint.mac } else { &hint.other };
    (!resolved.is_empty()).then(|| resolved.clone())
}

/// One help-overlay row — `HelpRow` from `keybinds.ts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpRow {
    pub id: String,
    pub group: String,
    pub group_label: String,
    pub label: String,
    pub chord: String,
    pub keywords: String,
}

/// `helpRows` — registry-projected rows for one leg: active bindings
/// only, platform-gated hints resolved, substring filter over
/// label + keywords + chord. Actions with no active chord are
/// omitted (they stay reachable via the palette, itself listed).
pub fn help_rows(leg: &str, query: &str) -> Vec<HelpRow> {
    let q = query.trim().to_lowercase();
    let group_label = |id: &str| {
        registry()
            .groups
            .iter()
            .find(|g| g.id == id)
            .map(|g| g.label.clone())
            .unwrap_or_else(|| id.to_string())
    };
    let mut rows = Vec::new();
    for action in &registry().actions {
        if !action.legs.iter().any(|l| l == leg) {
            continue;
        }
        for binding in &action.bindings {
            if binding.status != "active" {
                continue;
            }
            let Some(hint) = &binding.hint else { continue };
            let chord = if is_mac() { &hint.mac } else { &hint.other };
            if chord.is_empty() {
                continue;
            }
            let haystack = format!("{} {} {}", action.label, action.keywords, chord)
                .to_lowercase();
            if !q.is_empty() && !haystack.contains(&q) {
                continue;
            }
            rows.push(HelpRow {
                id: action.id.clone(),
                group: action.group.clone(),
                group_label: group_label(&action.group),
                label: action.label.clone(),
                chord: chord.clone(),
                keywords: action.keywords.clone(),
            });
        }
    }
    rows
}

/// Group ids in registry order with their labels — the help overlay's
/// section headers.
pub fn groups() -> Vec<(String, String)> {
    registry()
        .groups
        .iter()
        .map(|g| (g.id.clone(), g.label.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(meta: bool, ctrl: bool, alt: bool, shift: bool) -> KeyMods {
        KeyMods {
            meta,
            ctrl,
            alt,
            shift,
        }
    }

    #[test]
    fn registry_parses_and_covers_expected_actions() {
        let ids: Vec<&str> = registry().actions.iter().map(|a| a.id.as_str()).collect();
        for expected in [
            "app.palette",
            "app.help",
            "app.sidebar",
            "app.right_panel",
            "pane.focus_direction",
            "pane.find",
            "pane.last",
            "pane.scrollback_mode",
            "settings.search",
        ] {
            assert!(ids.contains(&expected), "missing {expected}");
        }
    }

    #[test]
    fn scrollback_mode_chord_is_platform_gated() {
        // ⌘⇧B on macOS, Ctrl+Shift+B elsewhere (issue #1265).
        if is_mac() {
            assert!(matches_action(
                "pane.scrollback_mode",
                "b",
                mods(true, false, false, true),
                "pane",
                "electron"
            ));
            assert!(!matches_action(
                "pane.scrollback_mode",
                "b",
                mods(false, true, false, true),
                "pane",
                "electron"
            ));
        } else {
            assert!(matches_action(
                "pane.scrollback_mode",
                "b",
                mods(false, true, false, true),
                "pane",
                "electron"
            ));
            assert!(!matches_action(
                "pane.scrollback_mode",
                "b",
                mods(true, false, false, true),
                "pane",
                "electron"
            ));
        }
        // Unmodified and alt-held presses never enter the mode.
        assert!(!matches_action(
            "pane.scrollback_mode",
            "b",
            mods(true, false, false, false),
            "pane",
            "electron"
        ));
        assert!(!matches_action(
            "pane.scrollback_mode",
            "b",
            mods(true, false, true, true),
            "pane",
            "electron"
        ));
    }

    #[test]
    fn palette_matches_ctrl_or_meta_on_every_platform() {
        assert!(matches_action(
            "app.palette",
            "k",
            mods(true, false, false, false),
            "global",
            "electron"
        ));
        assert!(matches_action(
            "app.palette",
            "k",
            mods(false, true, false, false),
            "global",
            "electron"
        ));
        assert!(!matches_action(
            "app.palette",
            "j",
            mods(true, false, false, false),
            "global",
            "electron"
        ));
    }

    #[test]
    fn help_chord_follows_mod_rule_and_alt_vetoes() {
        // On macOS meta is the mod; ctrl is not.
        if is_mac() {
            assert!(matches_action(
                "app.help",
                "/",
                mods(true, false, false, false),
                "global",
                "electron"
            ));
            assert!(!matches_action(
                "app.help",
                "/",
                mods(false, true, false, false),
                "global",
                "electron"
            ));
        } else {
            assert!(matches_action(
                "app.help",
                "/",
                mods(false, true, false, false),
                "global",
                "electron"
            ));
            assert!(!matches_action(
                "app.help",
                "/",
                mods(true, false, false, false),
                "global",
                "electron"
            ));
        }
        assert!(!matches_action(
            "app.help",
            "/",
            mods(true, false, true, false),
            "global",
            "electron"
        ));
        assert!(!matches_action(
            "app.help",
            "/",
            KeyMods::default(),
            "global",
            "electron"
        ));
    }

    #[test]
    fn os_gated_triggers_only_match_their_platform() {
        // app.sidebar is macOS-only; app.right_panel exists only on
        // herdr-ui and is alt-gated so it cannot shadow the sidebar.
        if is_mac() {
            for leg in ["electron", "herdr-ui", "ui-cpui"] {
                assert!(
                    matches_action("app.sidebar", "b", mods(true, false, false, false), "global", leg),
                    "sidebar chord missing on {leg}"
                );
            }
            // ⌥⌘B resolves to right_panel on herdr-ui, never sidebar.
            assert_eq!(
                match_keybind("b", mods(true, false, true, false), "global", "herdr-ui")
                    .map(|m| m.action_id)
                    .as_deref(),
                Some("app.right_panel")
            );
        } else {
            for leg in ["electron", "herdr-ui", "ui-cpui"] {
                assert!(!matches_action(
                    "app.sidebar",
                    "b",
                    mods(true, false, false, false),
                    "global",
                    leg
                ));
            }
        }
        // right_panel never matches on electron regardless of OS.
        assert!(!matches_action(
            "app.right_panel",
            "b",
            mods(true, true, true, false),
            "global",
            "electron"
        ));
        assert!(matches_action(
            "app.right_panel",
            "b",
            mods(true, true, true, false),
            "global",
            "herdr-ui"
        ));
    }

    #[test]
    fn key_args_resolve_direction_arguments() {
        let m = match_keybind(
            "ArrowLeft",
            if is_mac() {
                mods(true, false, false, false)
            } else {
                mods(false, true, true, false)
            },
            "canvas",
            "electron",
        );
        assert_eq!(
            m,
            Some(KeybindMatch {
                action_id: "pane.focus_direction".to_string(),
                arg: Some("left".to_string()),
            })
        );
        // herdr-ui has no canvas chord — legs must not advertise it.
        assert!(match_keybind(
            "ArrowLeft",
            mods(true, false, false, false),
            "canvas",
            "herdr-ui",
        )
        .is_none());
    }

    #[test]
    fn pane_last_follows_mod_rule_on_canvas() {
        let m = match_keybind(
            "`",
            if is_mac() {
                mods(true, false, false, false)
            } else {
                mods(false, true, false, false)
            },
            "canvas",
            "electron",
        );
        assert_eq!(m.map(|m| m.action_id), Some("pane.last".to_string()));
        // Shift/alt stay unconstrained like the DOM `mod` spec.
        assert!(match_keybind(
            "`",
            if is_mac() {
                mods(true, false, true, false)
            } else {
                mods(false, true, false, true)
            },
            "canvas",
            "ui-cpui",
        )
        .is_some());
        // The shifted char is a different key; bare and wrong-context
        // presses never dispatch.
        assert!(match_keybind(
            "~",
            mods(true, false, false, true),
            "canvas",
            "electron",
        )
        .is_none());
        assert!(match_keybind("`", mods(true, false, false, false), "pane", "electron").is_none());
        assert!(match_keybind("`", mods(true, false, false, false), "canvas", "herdr-ui").is_some());
    }

    #[test]
    fn help_rows_filter_by_leg_and_query() {
        let electron = help_rows("electron", "");
        assert!(electron.iter().any(|r| r.id == "app.palette"));
        assert!(electron.iter().any(|r| r.id == "settings.search"));
        assert!(!electron.iter().any(|r| r.id == "app.right_panel"));
        let herdr = help_rows("herdr-ui", "");
        assert!(herdr.iter().any(|r| r.id == "app.right_panel"));
        assert!(herdr.iter().any(|r| r.id == "settings.search"));
        assert!(!herdr.iter().any(|r| r.id == "pane.focus_direction"));
        assert!(help_rows("electron", "zzz-nothing").is_empty());
        // Every row carries a resolved chord and a known group.
        for row in &electron {
            assert!(!row.chord.is_empty());
            assert!(groups().iter().any(|(id, _)| *id == row.group));
        }
    }

    #[test]
    fn action_hint_resolves_platform_chord() {
        let hint = action_hint("app.palette", "electron").unwrap();
        assert_eq!(hint, if is_mac() { "⌘K" } else { "Ctrl+K" });
        assert_eq!(
            action_hint("app.help", "electron").as_deref(),
            Some(if is_mac() { "⌘/" } else { "Ctrl+/" })
        );
        // No chord on this OS -> no hint (sidebar is macOS-only).
        if !is_mac() {
            assert_eq!(action_hint("app.sidebar", "electron"), None);
        }
    }
}
