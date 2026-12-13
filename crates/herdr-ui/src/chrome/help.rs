//! Keyboard-shortcut help model (issue #1287) — projection of the
//! canonical `shared/keybinds.json` registry (`keybinds` crate, the
//! same file `src/lib/keybinds.ts` and the ui-cpui leg consume) onto
//! the GPUI help overlay. Rows are derived, never hand-listed, so the
//! overlay can never advertise a chord this host does not dispatch —
//! `legs` keeps `pane.focus_direction` out (pane focus moves through
//! palette rows) and `settings.search` in (bare `/` while settings
//! is open).

/// One help row — `keybinds::HelpRow`, the Rust port of the
/// Electron overlay's row shape.
pub type HelpEntry = keybinds::HelpRow;

/// Filtered groups in registry group order, empty groups dropped —
/// the `keybindGroups()` + filter pipeline of the Electron overlay.
/// The tuple's first element is the group's display label.
pub fn help_groups(query: &str) -> Vec<(String, Vec<HelpEntry>)> {
    let rows = keybinds::effective_help_rows("herdr-ui", query);
    keybinds::groups()
        .iter()
        .map(|(_, label)| {
            (
                label.clone(),
                rows.iter()
                    .filter(|r| r.group_label == *label)
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        })
        .filter(|(_, items)| !items.is_empty())
        .collect()
}

/// `matches()` in HelpOverlay.tsx — case-insensitive substring over
/// label + chord + keywords; empty query matches everything. The
/// registry's `help_rows` already applies the same filter, so this
/// remains only for callers holding a single row.
pub fn help_entry_matches(entry: &HelpEntry, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    entry.label.to_lowercase().contains(&q)
        || entry.chord.to_lowercase().contains(&q)
        || entry.keywords.to_lowercase().contains(&q)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_cover_every_group_and_have_unique_ids() {
        let groups = help_groups("");
        let entries: Vec<&HelpEntry> = groups.iter().flat_map(|(_, items)| items.iter()).collect();
        assert!(!entries.is_empty());
        let mut ids = std::collections::HashSet::new();
        for e in &entries {
            assert!(ids.insert(e.id.clone()), "duplicate help id {}", e.id);
            assert!(!e.label.is_empty());
            assert!(!e.chord.is_empty());
        }
        // Every registry group that has rows on this leg appears.
        for (label, items) in &groups {
            assert!(!items.is_empty(), "empty group {label}");
        }
    }

    #[test]
    fn leg_gated_actions_match_the_registry_contract() {
        let groups = help_groups("");
        let ids: Vec<&str> = groups
            .iter()
            .flat_map(|(_, items)| items.iter().map(|e| e.id.as_str()))
            .collect();
        // Chords this host dispatches are listed…
        for expected in [
            "app.palette",
            "app.help",
            "app.right_panel",
            "pane.find",
            "settings.search",
            "tab.next",
            "tab.previous",
        ] {
            assert!(ids.contains(&expected), "missing {expected}");
        }
        // macOS-only bindings resolve to an empty `other` hint and are
        // skipped by help_rows off-macOS — assert the gate, not presence.
        for expected in [
            "app.sidebar",
            "tab.create",
            "tab.close",
            "tab.goto",
            "tab.last",
            "pane.split_right",
            "pane.split_down",
            "pane.close",
            "pane.zoom",
            "pane.cycle",
        ] {
            assert_eq!(
                ids.contains(&expected),
                crate::shortcuts::is_mac(),
                "{expected} macOS gate"
            );
        }
        // …and chords it cannot reach never are.
        assert!(!ids.contains(&"pane.focus_direction"));
    }

    #[test]
    fn sidebar_entry_is_macos_only() {
        let has_sidebar = help_groups("")
            .iter()
            .flat_map(|(_, items)| items.iter())
            .any(|e| e.id == "app.sidebar");
        assert_eq!(has_sidebar, crate::shortcuts::is_mac());
    }

    #[test]
    fn filter_matches_label_chord_and_keywords() {
        let groups = help_groups("");
        let e = groups
            .iter()
            .flat_map(|(_, items)| items.iter())
            .find(|e| e.id == "pane.find")
            .unwrap();
        assert!(help_entry_matches(e, "find"));
        assert!(help_entry_matches(
            e,
            &keybinds::effective_action_hint("pane.find", "herdr-ui").unwrap()
        ));
        assert!(help_entry_matches(e, "text"));
        assert!(!help_entry_matches(e, "xyzzy"));
        assert!(help_entry_matches(e, "  "));
    }

    #[test]
    fn groups_drop_empty_results() {
        // "shortcut" matches only the help entry's own label/keywords —
        // substring semantics mean "find" would also hit "finder" and
        // "settings find" (same `includes` rule as the Electron overlay).
        let groups = help_groups("shortcut");
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].0, "General");
        assert!(help_groups("zzz-no-match").is_empty());
        assert!(!help_groups("").is_empty());
    }
}
