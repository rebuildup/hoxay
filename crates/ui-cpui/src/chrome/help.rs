//! Keyboard-shortcut help overlay (issue #1287) — projection of the
//! canonical `shared/keybinds.json` registry (`keybinds` crate, the
//! same file `src/lib/keybinds.ts` and the herdr-ui leg consume) onto
//! the CPUI shell. Rows are derived, never hand-listed, so the
//! overlay can never advertise a chord this host does not dispatch.
//!
//! Rendering reuses the palette's modal dialog mechanism — same honesty
//! rules: no fixture rows, the registry is the only content.

use cpui::accesskit::Role;
use cpui::{Key, Ui};

use crate::components::overlay::{aria_row, surface as aria_surface};

/// One help row — `keybinds::HelpRow`, the Rust port of the
/// Electron overlay's row shape.
pub type HelpEntry = keybinds::HelpRow;

/// `matches()` in HelpOverlay.tsx — case-insensitive substring over
/// label + chord + keywords; empty query matches everything. The
/// registry's `help_rows` already applies the same filter, so this
/// remains only for callers holding a single row.
pub fn entry_matches(entry: &HelpEntry, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    entry.label.to_lowercase().contains(&q)
        || entry.chord.to_lowercase().contains(&q)
        || entry.keywords.to_lowercase().contains(&q)
}

/// Grouped, filtered entries in registry group order (empty groups
/// dropped). The tuple's first element is the group's display label.
pub fn help_groups(query: &str) -> Vec<(String, Vec<HelpEntry>)> {
    let rows = keybinds::effective_help_rows("ui-cpui", query);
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

    /// Mutable access for the `ui.text_input` widget — caret,
    /// selection, IME and clipboard live inside the widget; this
    /// `String` is only the committed value it edits in place.
    pub fn query_mut(&mut self) -> &mut String {
        &mut self.query
    }

    /// Filtered groups under the current query.
    pub fn groups(&self) -> Vec<(String, Vec<HelpEntry>)> {
        help_groups(&self.query)
    }

    /// Per-frame keyboard handling while open. Editing keys never
    /// reach here — the focused `ui.text_input` claims them through
    /// `ctx.editables`/`KeySet::EDITING`, so appending `text` here
    /// would double-insert. Only the overlay-owned chord remains.
    pub fn handle_input(&mut self, keys: &[Key], _text: &str) {
        if !self.open {
            return;
        }
        for key in keys {
            if matches!(key, Key::Escape) {
                self.open = false;
                self.query.clear();
                return;
            }
        }
    }
}

/// Render the help overlay — scrim (click-to-close) + centered card,
/// the `HelpOverlay.tsx` `CommandDialog` analogue.
/// Returns whether the overlay card was rendered on this pass.
pub fn help_overlay(ui: &mut Ui<'_>, help: &mut HelpState) -> bool {
    const DIALOG: &str = "keyboard-shortcuts-help";
    if !help.open {
        if ui.is_dialog_open(DIALOG) {
            ui.close_dialog(DIALOG);
        }
        return false;
    }
    if !ui.is_dialog_open(DIALOG) {
        ui.open_dialog(DIALOG);
    }
    // Fade + rise on open (issue #1552), matching the vendor dialog
    // reveal; reduce-motion snaps via theme.motion = 0.
    let open_t = ui.fade("keyboard-help", true);
    let theme = ui.theme();
    let groups = help.groups();
    let total: usize = groups.iter().map(|(_, items)| items.len()).sum();

    let row_h = 33.0_f32;
    let list_h = (total as f32 * row_h).clamp(40.0, 320.0);
    let style = cpui::Style::column().w(560.0).rounded(10.0)
        .border(1.0, theme.border).bg(theme.surface).shadow(12.0, 2.0, theme.shadow)
        .opacity(open_t).offset(0.0, (1.0 - open_t) * 8.0);
    let shown = ui.dialog_content(DIALOG, "Keyboard shortcuts", cpui::Place::Center,
        style, cpui::Color::hex(0x000000).alpha(0.45 * open_t), |ui| {
            ui.column().w_fill().children(|ui| {
            // Query row — a real `ui.text_input` editor (IME,
            // selection, paste, focus and viewport come from the
            // widget, never manual `text` pushes). It mounts on drop
            // like every `ui.text_input` call site.
            ui.column().w_fill().children(|ui| {
                ui.row()
                    .w_fill()
                    .px(14.0)
                    .py(10.0)
                    .gap(8.0)
                    .items_center()
                    .children(|ui| {
                        let el = ui
                            .text_input(help.query_mut())
                            .placeholder("Search shortcuts")
                            .autofocus()
                            .small();
                        drop(el);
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
                                ui.text(group.as_str())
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
                                    ui.text(entry.label.clone()).text_sm();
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
    if shown.is_none() {
        help.open = false;
        help.query.clear();
    }
    help.open
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shortcuts;

    fn all_entries() -> Vec<HelpEntry> {
        help_groups("")
            .iter()
            .flat_map(|(_, items)| items.iter().cloned())
            .collect()
    }

    #[test]
    fn entries_cover_groups_with_unique_ids() {
        let entries = all_entries();
        assert!(!entries.is_empty());
        let mut ids = std::collections::HashSet::new();
        for e in &entries {
            assert!(ids.insert(e.id.clone()), "duplicate help id {}", e.id);
            assert!(!e.label.is_empty());
            assert!(!e.chord.is_empty());
        }
        assert!(entries.iter().any(|e| e.group == "general"));
        assert!(entries.iter().any(|e| e.group == "panes"));
    }

    #[test]
    fn leg_gated_actions_match_the_registry_contract() {
        let entries = all_entries();
        let ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        for expected in [
            "app.palette",
            "app.help",
            "app.settings",
            "settings.search",
            "pane.focus_direction",
            "pane.find",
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
                shortcuts::is_mac(),
                "{expected} macOS gate"
            );
        }
        // Not dispatched on this leg -> never advertised.
        assert!(!ids.contains(&"app.right_panel"));
    }

    #[test]
    fn sidebar_entry_is_macos_only() {
        let has_sidebar = all_entries().iter().any(|e| e.id == "app.sidebar");
        assert_eq!(has_sidebar, shortcuts::is_mac());
    }

    #[test]
    fn filter_matches_label_chord_and_keywords() {
        let e = all_entries()
            .into_iter()
            .find(|e| e.id == "pane.find")
            .unwrap();
        assert!(entry_matches(&e, "find"));
        assert!(entry_matches(
            &e,
            &crate::shortcuts::find_hint().unwrap_or_default()
        ));
        assert!(entry_matches(&e, "text"));
        assert!(!entry_matches(&e, "xyzzy"));
        assert!(entry_matches(&e, "  "));
    }

    #[test]
    fn groups_drop_empty_results() {
        let groups = help_groups("find");
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].0, "Panes");
        assert_eq!(groups[1].0, "Terminal");
        // `settings.search` carries a ui-cpui leg (issue #1605), so
        // "find" also surfaces the Settings group.
        assert_eq!(groups[2].0, "Settings");
        assert!(help_groups("zzz-no-match").is_empty());
    }

    #[test]
    fn state_toggle_resets_query_and_esc_closes() {
        let mut h = HelpState::new();
        h.toggle();
        assert!(h.open);
        // Editing goes through `query_mut` (the `ui.text_input`
        // widget's committed value) — `handle_input` no longer sees
        // text, so this simulates a widget edit, not a keystroke.
        h.query_mut().push_str("pane");
        assert_eq!(h.query(), "pane");
        // Stray frame text must not leak into the query — the widget
        // owns editing keys.
        h.handle_input(&[], "leak");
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
