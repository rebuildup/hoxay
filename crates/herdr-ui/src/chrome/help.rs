//! Keyboard-shortcut help model (issue #1287) — port of
//! `src/lib/prefs/keybinds.ts` + `src/shell/overlays/HelpOverlay.tsx`
//! filtering. Lists exactly the chords the GPUI shell dispatches —
//! derived from [`crate::shortcuts`] so the help surface can never
//! advertise a binding that does not exist (the same honesty rule the
//! Electron registry follows).
//!
//! Chord set note: the GPUI host has no ⌘/Ctrl+Alt+Arrow
//! `pane.focus_direction` shell chord (pane focus moves through
//! palette rows), so — unlike the Electron registry — no pane-focus
//! entry appears here.

use crate::shortcuts;

/// Display order of help groups — mirrors the Electron overlay's
/// `GROUP_ORDER` (`General`, `Navigation`, `Panes`).
pub const HELP_GROUP_ORDER: [HelpGroup; 3] = [
    HelpGroup::General,
    HelpGroup::Navigation,
    HelpGroup::Panes,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HelpGroup {
    General,
    Navigation,
    Panes,
}

impl HelpGroup {
    pub fn label(self) -> &'static str {
        match self {
            HelpGroup::General => "General",
            HelpGroup::Navigation => "Navigation",
            HelpGroup::Panes => "Panes",
        }
    }
}

/// One help row — `KeybindEntry` minus the Electron-only fields.
#[derive(Debug, Clone)]
pub struct HelpEntry {
    pub id: &'static str,
    pub group: HelpGroup,
    /// Action description shown left of the chord.
    pub label: &'static str,
    /// Platform-resolved chord label ("⌘K", "⌥⌘B", "⌘F").
    pub chord: String,
    /// Extra match terms for the overlay's filter.
    pub keywords: &'static str,
}

/// `keybindEntries()` — the effective app chords for this build.
/// Entries that only exist on one OS (the ⌘B sidebar binding) are
/// omitted elsewhere, same rule as `sidebar_hint()`.
pub fn help_entries() -> Vec<HelpEntry> {
    let mut entries = vec![
        HelpEntry {
            id: "palette",
            group: HelpGroup::General,
            label: "Command palette",
            // `palette_chord` accepts Meta **or** Ctrl on every
            // platform; the label names the platform-primary chord.
            chord: if shortcuts::is_mac() {
                "⌘K".to_string()
            } else {
                "Ctrl+K".to_string()
            },
            keywords: "commands search actions",
        },
        HelpEntry {
            id: "help",
            group: HelpGroup::General,
            label: "Keyboard shortcuts",
            chord: shortcuts::help_hint().to_string(),
            keywords: "help keys shortcuts overlay",
        },
        HelpEntry {
            id: "right-panel",
            group: HelpGroup::General,
            label: "Toggle plugins panel",
            chord: shortcuts::right_panel_hint().to_string(),
            keywords: "panel plugins dock",
        },
        HelpEntry {
            id: "settings-search",
            group: HelpGroup::General,
            label: "Search settings",
            // Context-scoped like the TS `/` handler — only while the
            // settings overlay is open (issue #753).
            chord: "/".to_string(),
            keywords: "settings find",
        },
        HelpEntry {
            id: "goto",
            group: HelpGroup::Navigation,
            label: "Go to workspace, tab or pane",
            // No dedicated chord — reached through the palette; the
            // row exists so the overlay explains where navigation
            // lives (mirrors the Electron `goto` entry's ⌘K label).
            chord: if shortcuts::is_mac() {
                "⌘K".to_string()
            } else {
                "Ctrl+K".to_string()
            },
            keywords: "jump navigate finder",
        },
        HelpEntry {
            id: "pane-find",
            group: HelpGroup::Panes,
            label: "Find in pane",
            chord: shortcuts::find_hint().to_string(),
            keywords: "search find text",
        },
    ];
    if let Some(hint) = shortcuts::sidebar_hint() {
        entries.push(HelpEntry {
            id: "sidebar",
            group: HelpGroup::General,
            label: "Toggle sidebar",
            chord: hint.to_string(),
            keywords: "sidebar navigation",
        });
    }
    entries
}

/// `matches()` in HelpOverlay.tsx — case-insensitive substring over
/// label + chord + keywords; empty query matches everything.
pub fn help_entry_matches(entry: &HelpEntry, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    entry.label.to_lowercase().contains(&q)
        || entry.chord.to_lowercase().contains(&q)
        || entry.keywords.to_lowercase().contains(&q)
}

/// Filtered groups in [`HELP_GROUP_ORDER`], empty groups dropped —
/// the `keybindGroups()` + filter pipeline of the Electron overlay.
pub fn help_groups(query: &str) -> Vec<(HelpGroup, Vec<HelpEntry>)> {
    let entries = help_entries();
    HELP_GROUP_ORDER
        .iter()
        .map(|group| {
            (
                *group,
                entries
                    .iter()
                    .filter(|e| e.group == *group && help_entry_matches(e, query))
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        })
        .filter(|(_, items)| !items.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_cover_every_group_and_have_unique_ids() {
        let entries = help_entries();
        let mut ids = std::collections::HashSet::new();
        for e in &entries {
            assert!(ids.insert(e.id), "duplicate help id {}", e.id);
            assert!(!e.label.is_empty());
            assert!(!e.chord.is_empty());
        }
        for group in HELP_GROUP_ORDER {
            assert!(
                entries.iter().any(|e| e.group == group),
                "group {:?} has no entries",
                group
            );
        }
    }

    #[test]
    fn sidebar_entry_is_macos_only() {
        let has_sidebar = help_entries().iter().any(|e| e.id == "sidebar");
        assert_eq!(has_sidebar, shortcuts::is_mac());
    }

    #[test]
    fn filter_matches_label_chord_and_keywords() {
        let e = help_entries()
            .into_iter()
            .find(|e| e.id == "pane-find")
            .unwrap();
        assert!(help_entry_matches(&e, "find"));
        assert!(help_entry_matches(&e, shortcuts::find_hint()));
        assert!(help_entry_matches(&e, "text"));
        assert!(!help_entry_matches(&e, "xyzzy"));
        assert!(help_entry_matches(&e, "  "));
    }

    #[test]
    fn groups_drop_empty_results() {
        // "shortcut" matches only the help entry's own label/keywords —
        // substring semantics mean "find" would also hit "finder" and
        // "settings find" (same `includes` rule as the Electron overlay).
        let groups = help_groups("shortcut");
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].0, HelpGroup::General);
        assert!(help_groups("zzz-no-match").is_empty());
        assert_eq!(
            help_groups("").iter().map(|(g, _)| *g).collect::<Vec<_>>(),
            HELP_GROUP_ORDER.to_vec()
        );
    }
}
