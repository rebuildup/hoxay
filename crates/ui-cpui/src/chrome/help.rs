//! Keyboard-shortcut help overlay (issue #1287) — port of
//! `src/lib/prefs/keybinds.ts` + `src/shell/overlays/HelpOverlay.tsx`
//! for the CPUI shell. Lists exactly the chords this host dispatches
//! (derived from [`crate::shortcuts`]) so the overlay can never
//! advertise a binding that does not exist.
//!
//! Rendering reuses the palette overlay mechanism (`ui.overlay`
//! scrim + centered card) — same slice-D mechanism, same honesty
//! rules: no fixture rows, the registry is the only content.

use cpui::accesskit::Role;
use cpui::{Key, Ui};

use crate::components::overlay::{aria_row, surface as aria_surface};

/// One help row — `KeybindEntry` from `keybinds.ts`.
#[derive(Clone, Debug, PartialEq)]
pub struct HelpEntry {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    /// Platform-resolved chord label ("⌘K", "⌥⌘B", "⌘F").
    pub chord: String,
    /// Extra match terms for the filter.
    pub keywords: &'static str,
}

/// `keybindEntries()` — the effective app chords for this build.
/// Entries that only exist on one OS are omitted elsewhere, same rule
/// as `sidebar_hint()`.
pub fn help_entries() -> Vec<HelpEntry> {
    let mut entries = vec![
        HelpEntry {
            id: "palette",
            group: "General",
            label: "Command palette",
            // `palette_chord` accepts Meta **or** Ctrl on every
            // platform; the label names the platform-primary chord.
            chord: if crate::shortcuts::is_mac() {
                "⌘K".to_string()
            } else {
                "Ctrl+K".to_string()
            },
            keywords: "commands search actions",
        },
        HelpEntry {
            id: "help",
            group: "General",
            label: "Keyboard shortcuts",
            chord: crate::shortcuts::help_hint().to_string(),
            keywords: "help keys shortcuts overlay",
        },
        HelpEntry {
            id: "pane-focus",
            group: "Panes",
            label: "Focus pane in a direction",
            chord: format!(
                "{} {} {} {}",
                crate::shortcuts::pane_focus_hint("left"),
                crate::shortcuts::pane_focus_hint("right"),
                crate::shortcuts::pane_focus_hint("up"),
                crate::shortcuts::pane_focus_hint("down"),
            ),
            keywords: "arrow focus move pane direction",
        },
        HelpEntry {
            id: "pane-find",
            group: "Panes",
            label: "Find in pane",
            chord: crate::shortcuts::find_hint().to_string(),
            keywords: "search find text",
        },
    ];
    if let Some(hint) = crate::shortcuts::sidebar_hint() {
        entries.push(HelpEntry {
            id: "sidebar",
            group: "General",
            label: "Toggle sidebar",
            chord: hint.to_string(),
            keywords: "sidebar navigation",
        });
    }
    entries
}

/// `matches()` in HelpOverlay.tsx — case-insensitive substring over
/// label + chord + keywords; empty query matches everything.
fn entry_matches(entry: &HelpEntry, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    entry.label.to_lowercase().contains(&q)
        || entry.chord.to_lowercase().contains(&q)
        || entry.keywords.to_lowercase().contains(&q)
}

/// Grouped, filtered entries in display order (empty groups dropped).
pub fn help_groups(query: &str) -> Vec<(&'static str, Vec<HelpEntry>)> {
    const ORDER: [&str; 3] = ["General", "Navigation", "Panes"];
    let entries = help_entries();
    ORDER
        .iter()
        .map(|group| {
            (
                *group,
                entries
                    .iter()
                    .filter(|e| e.group == *group && entry_matches(e, query))
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        })
        .filter(|(_, items)| !items.is_empty())
        .collect()
}

/// Help overlay UI state — open flag + live filter query. Rows carry
/// no action, so there is no selection index (the Electron overlay's
/// rows are informational only).
#[derive(Default)]
pub struct HelpState {
    pub open: bool,
    query: String,
}

impl HelpState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Toggle open/closed; opening resets the query (issue #417 rule).
    pub fn toggle(&mut self) {
        self.open = !self.open;
        if self.open {
            self.query.clear();
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// Filtered groups under the current query.
    pub fn groups(&self) -> Vec<(&'static str, Vec<HelpEntry>)> {
        help_groups(&self.query)
    }

    /// Per-frame keyboard handling while open — same vocabulary as
    /// [`crate::palette::PaletteState::handle_input`] minus Enter/nav
    /// (rows are informational).
    pub fn handle_input(&mut self, keys: &[Key], text: &str) {
        if !self.open {
            return;
        }
        for key in keys {
            match key {
                Key::Escape => {
                    self.open = false;
                    self.query.clear();
                    return;
                }
                Key::Backspace => {
                    self.query.pop();
                }
                _ => {}
            }
        }
        if !text.is_empty() {
            self.query.push_str(text);
        }
    }
}

/// Render the help overlay — scrim (click-to-close) + centered card,
/// the `HelpOverlay.tsx` `CommandDialog` analogue.
pub fn help_overlay(ui: &mut Ui<'_>, help: &mut HelpState) {
    if !help.open {
        return;
    }
    let theme = ui.theme();
    let groups = help.groups();
    let total: usize = groups.iter().map(|(_, items)| items.len()).sum();

    // Scrim — full-window translucent layer; a click outside the card
    // closes (same as `palette_overlay`).
    let (_, scrim) = ui
        .overlay(cpui::Place::Fill)
        .bg(cpui::Color::hex(0x000000).alpha(0.45))
        .children_with_response(|ui| {
            ui.column().w_fill().h_fill();
        });
    if scrim.clicked() {
        help.open = false;
        help.query.clear();
        return;
    }

    let row_h = 33.0_f32;
    let list_h = (total as f32 * row_h).clamp(40.0, 320.0);
    ui.overlay(cpui::Place::Center)
        .w(560.0)
        .rounded(10.0)
        .border(1.0, theme.border)
        .bg(theme.surface)
        .shadow_md()
        .children(|ui| {
            aria_surface(ui, Role::Dialog, "Keyboard shortcuts", true, false, |ui| {
            ui.column().w_fill().children(|ui| {
            // Query row.
            ui.column().w_fill().children(|ui| {
                ui.row()
                    .w_fill()
                    .px(14.0)
                    .py(10.0)
                    .gap(8.0)
                    .items_center()
                    .children(|ui| {
                        ui.text("Search shortcuts")
                            .text_sm()
                            .text_color(theme.muted_foreground);
                        ui.text(if help.query().is_empty() {
                            "Type to filter…".to_string()
                        } else {
                            help.query().to_string()
                        })
                        .text_sm()
                        .when(!help.query().is_empty(), |t| {
                            t.text_color(theme.foreground)
                        });
                    });
                ui.column().w_fill().h(1.0).bg(theme.border);
            });

            // Grouped chord list.
            ui.scroll()
                .w_fill()
                .h(list_h)
                .p(6.0)
                .gap(2.0)
                .children(|ui| {
                    aria_surface(ui, Role::ListBox, "Shortcuts", true, false, |ui| {
                    ui.column().w_fill().gap(2.0).children(|ui| {
                    if groups.is_empty() {
                        ui.row().px(10.0).py(8.0).children(|ui| {
                            ui.text("No shortcuts match.")
                                .text_sm()
                                .text_color(theme.muted_foreground);
                        });
                    }
                    for (group, items) in &groups {
                        ui.row()
                            .px(10.0)
                            .pt(8.0)
                            .pb(2.0)
                            .children(|ui| {
                                ui.text(*group)
                                    .text_sm()
                                    .text_color(theme.muted_foreground);
                            });
                        for entry in items {
                            let label = entry.label.to_string();
                            aria_row(ui, Role::ListBoxOption, &label)
                                .w_fill()
                                .px(10.0)
                                .py(7.0)
                                .rounded(6.0)
                                .items_center()
                                .justify_between()
                                .children(|ui| {
                                    ui.text(entry.label).text_sm();
                                    ui.text(entry.chord.clone())
                                        .text_sm()
                                        .text_color(theme.muted_foreground);
                                });
                        }
                    }
                    });
                    });
                });

            // Footer — only Esc Close; rows carry no action
            // (HelpOverlay.tsx parity).
            ui.column().w_fill().children(|ui| {
                ui.column().w_fill().h(1.0).bg(theme.border);
                ui.row()
                    .w_fill()
                    .px(14.0)
                    .py(8.0)
                    .children(|ui| {
                        ui.text("esc close")
                            .text_sm()
                            .text_color(theme.muted_foreground);
                    });
            });
            });
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shortcuts;

    #[test]
    fn entries_cover_groups_with_unique_ids() {
        let entries = help_entries();
        let mut ids = std::collections::HashSet::new();
        for e in &entries {
            assert!(ids.insert(e.id), "duplicate help id {}", e.id);
            assert!(!e.label.is_empty());
            assert!(!e.chord.is_empty());
        }
        assert!(entries.iter().any(|e| e.group == "General"));
        assert!(entries.iter().any(|e| e.group == "Panes"));
    }

    #[test]
    fn sidebar_entry_is_macos_only() {
        let has_sidebar = help_entries().iter().any(|e| e.id == "sidebar");
        assert_eq!(has_sidebar, shortcuts::sidebar_hint().is_some());
    }

    #[test]
    fn filter_matches_label_chord_and_keywords() {
        let e = help_entries()
            .into_iter()
            .find(|e| e.id == "pane-find")
            .unwrap();
        assert!(entry_matches(&e, "find"));
        assert!(entry_matches(&e, shortcuts::find_hint()));
        assert!(entry_matches(&e, "text"));
        assert!(!entry_matches(&e, "xyzzy"));
        assert!(entry_matches(&e, "  "));
    }

    #[test]
    fn groups_drop_empty_results() {
        let groups = help_groups("find");
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].0, "Panes");
        assert!(help_groups("zzz-no-match").is_empty());
    }

    #[test]
    fn state_toggle_resets_query_and_esc_closes() {
        let mut h = HelpState::new();
        h.toggle();
        assert!(h.open);
        h.handle_input(&[], "pane");
        assert_eq!(h.query(), "pane");
        h.toggle();
        assert!(!h.open);
        h.toggle();
        assert!(h.open);
        assert_eq!(h.query(), "");
        h.handle_input(&[Key::Escape], "");
        assert!(!h.open);
    }
}
