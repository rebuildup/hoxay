//! Command palette overlay (issue #1006, parent #940, slice D).
//!
//! ⌘K / Ctrl+K toggles a centered palette listing real navigation
//! actions derived from live [`BridgeHost`] snapshots — workspace
//! switches and the settings route — the same targets the Electron
//! client's command menu exposes. The palette owns all keyboard input
//! while open (the terminal host suppresses keys via
//! `TerminalHost::suppress_input`), filters actions by a typed query,
//! and runs the selected action through the bridge + router, never
//! fixture data.
//!
//! Rendering is an `ui.overlay` scrim (`Place::Fill`) + centered card
//! (`Place::Center`) inside the root `ui.stack` — the last slice-D
//! overlay mechanism this CPUI fork provides.

use cpui::accesskit::Role;
use cpui::{Key, Ui};

use crate::components::overlay::{aria_row, glass_surface, surface as aria_surface};
use protocol_codec::SessionSnapshot;

/// Palette UI state. `open` is public so the app can gate terminal
/// input; the rest only changes through [`Self::handle_input`],
/// [`Self::move_selection`] and [`Self::pick`].
#[derive(Default)]
pub struct PaletteState {
    pub open: bool,
    query: String,
    index: usize,
    /// Enter was pressed this frame — resolved against the filtered
    /// list at render time (the list needs live snapshot data).
    enter: bool,
    /// Accumulated ↑/↓ presses since the last render; applied with
    /// wraparound once the filtered length is known.
    nav_delta: isize,
    /// Action picked this frame — taken and executed by the app.
    pending: Option<PaletteAction>,
}

/// One runnable palette row.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteAction {
    pub label: String,
    /// Extra match text (ids, aliases) — substring-filtered with label.
    pub keywords: String,
    /// Dimmed right-side hint.
    pub hint: String,
    pub run: PaletteRun,
}

/// Where a palette action navigates.
#[derive(Clone, Debug, PartialEq)]
pub enum PaletteRun {
    /// `select_workspace` on the machine + `#/machine/ws` route — the
    /// same pair the sidebar row performs.
    Workspace { machine: String, workspace_id: String },
    /// `#/settings[/section]` route.
    Settings { section: Option<String> },
    /// Open the keyboard-shortcut help overlay (issue #1287) —
    /// executed by the app like `Panel`, not the router.
    Help,
    /// Open (or focus) a right-panel surface on the current scope —
    /// the Electron pane-context/header entries, reachable here until
    /// those menus land.
    Panel {
        surface: crate::right_panel::RightPanelSurface,
    },
}

impl PaletteState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Toggle open/closed; opening resets the query and selection.
    pub fn toggle(&mut self) {
        self.open = !self.open;
        if self.open {
            self.reset();
        }
    }

    fn reset(&mut self) {
        self.query.clear();
        self.index = 0;
        self.enter = false;
        self.nav_delta = 0;
    }

    /// Consume a picked action (Enter resolution or row click). The
    /// app runs it after rendering via [`Self::take_pending`].
    pub fn take_pending(&mut self) -> Option<PaletteAction> {
        self.pending.take()
    }

    /// Per-frame keyboard handling while open. `keys`/`text` are the
    /// [`cpui::input::Input`] fields snapshotted by the caller — the
    /// borrow ends before render so `Ui` stays usable.
    pub fn handle_input(&mut self, keys: &[Key], text: &str) {
        if !self.open {
            return;
        }
        for key in keys {
            match key {
                Key::Escape => {
                    self.open = false;
                    self.reset();
                    return;
                }
                Key::Enter => self.enter = true,
                Key::Up => self.nav_delta -= 1,
                Key::Down => self.nav_delta += 1,
                Key::Backspace => {
                    self.query.pop();
                    self.index = 0;
                }
                _ => {}
            }
        }
        if !text.is_empty() {
            self.query.push_str(text);
            self.index = 0;
        }
    }

    /// Actions matching the current query, in stable order:
    /// workspaces of the effective machine first, then settings
    /// sections. Built fresh each frame from live snapshots — never
    /// cached, never fixture data.
    pub fn actions(machine: &str, snapshot: Option<&SessionSnapshot>) -> Vec<PaletteAction> {
        let mut actions = Vec::new();
        if let Some(workspaces) = snapshot.and_then(|s| s.workspaces.as_ref()) {
            for ws in workspaces {
                let ws_id = ws.workspace_id.clone().unwrap_or_default();
                if ws_id.is_empty() {
                    continue;
                }
                let label = ws
                    .label
                    .clone()
                    .or_else(|| ws.workspace_id.clone())
                    .unwrap_or_else(|| "workspace".into());
                let number = ws.number.as_ref().and_then(|n| {
                    n.as_i64().or_else(|| n.as_u64().map(|u| u as i64))
                });
                let title = match number {
                    Some(n) => format!("{n}. {label}"),
                    None => label,
                };
                actions.push(PaletteAction {
                    label: format!("Go to workspace {title}"),
                    keywords: format!("{ws_id} {title}"),
                    hint: "workspace".into(),
                    run: PaletteRun::Workspace {
                        machine: machine.to_string(),
                        workspace_id: ws_id,
                    },
                });
            }
        }
        // Settings route entries — the ported settings surfaces
        // (#939) cover these sections.
        for (section, hint) in [
            (None, "settings"),
            (Some("general"), "settings/general"),
            (Some("terminal"), "settings/terminal"),
            (Some("launch-login"), "settings/launch-login"),
        ] {
            actions.push(PaletteAction {
                label: match section {
                    None => "Open Settings".to_string(),
                    Some(s) => format!("Settings: {s}"),
                },
                keywords: section.unwrap_or("settings").to_string(),
                hint: hint.into(),
                run: PaletteRun::Settings {
                    section: section.map(str::to_string),
                },
            });
        }
        // "Keyboard shortcuts" — the Electron `onOpenHelp` palette row
        // (issue #1287); opens the same overlay mod+/ toggles.
        actions.push(PaletteAction {
            label: "Keyboard shortcuts".to_string(),
            keywords: "help keys shortcuts overlay bindings".to_string(),
            hint: crate::shortcuts::help_hint().unwrap_or_default(),
            run: PaletteRun::Help,
        });
        // Right-panel surfaces — every kind `for_kind` can construct
        // (pane-scoped `git` waits for the context-menu path).
        for kind in crate::right_panel::RightPanelSurface::openable_kinds() {
            if let Some(surface) = crate::right_panel::RightPanelSurface::for_kind(kind) {
                let title = surface.title();
                actions.push(PaletteAction {
                    label: format!("Panel: {title}"),
                    keywords: format!("{kind} panel right"),
                    hint: "panel".into(),
                    run: PaletteRun::Panel { surface },
                });
            }
        }
        actions
    }

    /// Query-filtered view of `actions` (case-insensitive substring on
    /// label + keywords).
    pub fn filtered<'a>(&self, actions: &'a [PaletteAction]) -> Vec<&'a PaletteAction> {
        let query = self.query.trim().to_lowercase();
        actions
            .iter()
            .filter(|a| {
                query.is_empty()
                    || a.label.to_lowercase().contains(&query)
                    || a.keywords.to_lowercase().contains(&query)
            })
            .collect()
    }

    /// Apply accumulated ↑/↓ presses with wraparound over `len` rows,
    /// then clamp the index into range. Called once per render with
    /// the filtered length.
    pub fn settle_selection(&mut self, len: usize) {
        if len == 0 {
            self.index = 0;
        } else {
            if self.nav_delta != 0 {
                let next = self.index as isize + self.nav_delta;
                self.index = next.rem_euclid(len as isize) as usize;
                self.nav_delta = 0;
            }
            self.index = self.index.min(len - 1);
        }
    }

    /// Whether Enter was pressed since the last render.
    pub fn take_enter(&mut self) -> bool {
        std::mem::take(&mut self.enter)
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// Set the pending action directly (row click path).
    pub fn pick(&mut self, action: PaletteAction) {
        self.pending = Some(action);
        self.open = false;
        self.reset();
    }
}

/// Execute a picked action — bridge call + route navigation, the same
/// pair the sidebar/settings chrome performs.
pub fn run_action(action: &PaletteAction, bridge: &mut crate::bridge_host::BridgeHost, router: &mut crate::router::Router) {
    match &action.run {
        PaletteRun::Workspace {
            machine,
            workspace_id,
        } => {
            bridge.select_workspace(machine, workspace_id, machine);
            router.navigate(&crate::router::Router::workspace_hash(machine, workspace_id));
        }
        PaletteRun::Settings { section } => {
            router.navigate(&crate::router::Router::settings_hash(section.as_deref()));
        }
        // Panel/Help opens are executed by the app — they need the
        // right-panel store + scope / help state, not the router.
        PaletteRun::Panel { .. } | PaletteRun::Help => {}
    }
}

/* ------------------------------- render ------------------------------- */

/// Render the palette overlay. Call inside the root `ui.stack()` after
/// the body — scrim first (click-to-close), then the centered card.
/// Enter is resolved here against the filtered list; picks land in
/// [`PaletteState::take_pending`] for the app to execute.
/// Returns whether the overlay card was rendered on this pass.
pub fn palette_overlay(ui: &mut Ui<'_>, palette: &mut PaletteState, actions: &[PaletteAction]) -> bool {
    if !palette.open {
        return false;
    }
    let theme = ui.theme();
    let filtered = palette.filtered(actions);
    palette.settle_selection(filtered.len());

    // Enter resolves against the row the selection currently points at.
    if palette.take_enter() {
        if let Some(action) = filtered.get(palette.index()) {
            palette.pick((*action).clone());
        }
        return false;
    }

    // Scrim — full-window translucent layer; a click outside the card
    // closes. The card is a later stack sibling so its own responses
    // win hit-testing inside its bounds.
    let (_, scrim) = ui
        .overlay(cpui::Place::Fill)
        .bg(cpui::Color::hex(0x000000).alpha(0.45))
        .children_with_response(|ui| {
            ui.column().w_fill().h_fill();
        });
    if scrim.clicked() {
        palette.open = false;
        palette.reset();
        return false;
    }

    // Centered card — fixed width, content height capped by the list.
    let row_h = 33.0_f32;
    let list_h = (filtered.len() as f32 * row_h).clamp(40.0, 320.0);
    let tokens = crate::tokens::tokens(theme.is_dark());
    let width = 576.0_f32.min((ui.window_size().0 - 2.0 * cpui::FLOAT_GAP).max(0.0));
    let glass = if palette.query().is_empty() {
        // PDomE: default palette; the query and empty variants specify shadow only.
        glass_surface(tokens, 16.0).backdrop_blur(16.0).shadow(40.0, 24.0, tokens.overlay_shadow)
    } else {
        glass_surface(tokens, 12.0).shadow(32.0, 12.0, tokens.overlay_shadow)
    };
    ui.overlay(cpui::Place::Center)
        .style(glass.w(width).overflow_hidden())
        .children(|ui| {
            aria_surface(ui, Role::Dialog, "Command palette", true, false, |ui| {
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
                        ui.text("Search commands")
                            .text_sm()
                            .text_color(theme.muted_foreground);
                        ui.text(if palette.query().is_empty() {
                            "Type to filter…".to_string()
                        } else {
                            palette.query().to_string()
                        })
                        .text_sm()
                        .when(!palette.query().is_empty(), |t| {
                            t.text_color(theme.foreground)
                        });
                    });
                ui.column().w_fill().h(1.0).bg(theme.border);
            });

            // Action list — scrolls once the filtered set outgrows the
            // card cap (panel entries push the total past it).
            ui.scroll()
                .w_fill()
                .h(list_h)
                .p(6.0)
                .gap(2.0)
                .children(|ui| {
                    aria_surface(ui, Role::ListBox, "Commands", true, false, |ui| {
                    ui.column().w_fill().gap(2.0).children(|ui| {
                    if filtered.is_empty() {
                        ui.row().px(10.0).py(8.0).children(|ui| {
                            ui.text("No matching commands")
                                .text_sm()
                                .text_color(theme.muted_foreground);
                        });
                    }
                    for (i, action) in filtered.iter().enumerate() {
                        let selected_row = i == palette.index();
                        let action = (*action).clone();
                        let opt_label = action.label.clone();
                        let row = aria_row(ui, Role::ListBoxOption, &opt_label)
                            .w_fill()
                            .px(10.0)
                            .py(7.0)
                            .rounded(6.0)
                            .items_center()
                            .justify_between()
                            // Canonical CommandItem: selected =
                            // `bg-foreground/[0.09]`, hover = subtle
                            // accent — `ui.theme().accent` is primary,
                            // so use foreground alphas directly.
                            .when(selected_row, |r| {
                                r.bg(theme.foreground.alpha(0.09))
                            })
                            .hover(|s| s.bg(theme.foreground.alpha(0.04)));
                        let (_, response) = row.children_with_response(|ui| {
                            ui.text(action.label.clone()).text_sm();
                            ui.text(action.hint.clone())
                                .text_sm()
                                .text_color(theme.muted_foreground);
                        });
                        if response.hovered() {
                            ui.set_cursor(cpui::CursorIcon::Pointer);
                        }
                        if response.clicked() {
                            palette.pick(action);
                        }
                    }
                    });
                    });
                });

            // Footer hints.
            ui.column().w_fill().children(|ui| {
                ui.column().w_fill().h(1.0).bg(theme.border);
                ui.row()
                    .w_fill()
                    .px(14.0)
                    .py(8.0)
                    .gap(12.0)
                    .children(|ui| {
                        for hint in ["↑↓ navigate", "↵ select", "esc close"] {
                            ui.text(hint)
                                .text_sm()
                                .text_color(theme.muted_foreground);
                        }
                    });
            });
            });
            });
        });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::Key;

    fn actions() -> Vec<PaletteAction> {
        PaletteState::actions("local", None)
    }

    #[test]
    fn settings_actions_always_present() {
        let acts = actions();
        assert!(acts.iter().any(|a| a.label == "Open Settings"));
        assert!(acts
            .iter()
            .any(|a| a.run == PaletteRun::Settings { section: Some("terminal".into()) }));
    }

    #[test]
    fn query_filters_label_and_keywords() {
        let p = PaletteState {
            open: true,
            query: "terminal".into(),
            ..Default::default()
        };
        let acts = actions();
        let filtered = p.filtered(&acts);
        assert!(!filtered.is_empty());
        assert!(filtered
            .iter()
            .all(|a| a.label.to_lowercase().contains("terminal")
                || a.keywords.to_lowercase().contains("terminal")));
    }

    #[test]
    fn handle_input_esc_close_and_enter_flag() {
        let mut p = PaletteState {
            open: true,
            ..Default::default()
        };
        p.handle_input(&[Key::Enter], "");
        assert!(p.take_enter());
        assert!(!p.take_enter());
        p.handle_input(&[Key::Escape], "");
        assert!(!p.open);
    }

    #[test]
    fn text_and_backspace_update_query() {
        let mut p = PaletteState {
            open: true,
            ..Default::default()
        };
        p.handle_input(&[], "set");
        assert_eq!(p.query(), "set");
        p.handle_input(&[Key::Backspace], "");
        assert_eq!(p.query(), "se");
    }

    #[test]
    fn settle_selection_wraps_and_clamps() {
        let mut p = PaletteState {
            open: true,
            index: 0,
            nav_delta: -1,
            ..Default::default()
        };
        p.settle_selection(3);
        assert_eq!(p.index(), 2);
        p.nav_delta = 5;
        p.settle_selection(3);
        assert_eq!(p.index(), 1);
        p.settle_selection(0);
        assert_eq!(p.index(), 0);
    }

    #[test]
    fn pick_sets_pending_and_closes() {
        let mut p = PaletteState {
            open: true,
            ..Default::default()
        };
        let action = actions().remove(0);
        p.pick(action.clone());
        assert!(!p.open);
        assert_eq!(p.take_pending(), Some(action));
        assert!(p.take_pending().is_none());
    }
}
