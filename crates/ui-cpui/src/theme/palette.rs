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

use crate::components::overlay::{aria_row, glass_surface};
use crate::lucide::Icon;
use crate::tokens::Tokens;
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
        let movement = std::mem::take(&mut self.nav_delta);
        if len == 0 {
            self.index = 0;
        } else {
            if movement != 0 {
                let next = self.index as isize + movement;
                self.index = next.rem_euclid(len as isize) as usize;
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

/// Render the palette over the product shell. Selection uses the filtered
/// live actions, with picks delivered to the app after the render.
pub fn palette_overlay(ui: &mut Ui<'_>, palette: &mut PaletteState, actions: &[PaletteAction]) -> bool {
    if !palette.open {
        return false;
    }

    let filtered = palette.filtered(actions);
    palette.settle_selection(filtered.len());
    if palette.take_enter() {
        if let Some(action) = filtered.get(palette.index()) {
            palette.pick((*action).clone());
            return false;
        }
    }

    let theme = ui.theme();
    let tokens = crate::tokens::tokens(theme.is_dark());
    let (_, scrim) = ui
        .overlay(cpui::Place::Fill)
        .bg(tokens.scrim)
        .children_with_response(|ui| {
            ui.column().w_fill().h_fill();
        });
    if scrim.clicked() {
        palette.open = false;
        palette.reset();
        return false;
    }

    let empty = filtered.is_empty();
    let default = palette.query().is_empty();
    let (window_width, window_height) = ui.window_size();
    let width = 576.0_f32.min((window_width - 2.0 * cpui::FLOAT_GAP).max(0.0));
    let height = if empty { 420.0_f32 } else { 500.0_f32 }
        .min((window_height - 2.0 * cpui::FLOAT_GAP).max(0.0));
    let top = 90.0_f32.min((window_height - height) / 2.0);
    let radius = if default { 16.0 } else { 12.0 };
    let glass = if default {
        glass_surface(tokens, radius).backdrop_blur(16.0).shadow(40.0, 24.0, tokens.overlay_shadow)
    } else {
        glass_surface(tokens, radius).shadow(32.0, 12.0, tokens.overlay_shadow)
    };
    ui.overlay(cpui::Place::At((window_width - width) / 2.0, top)).children(|ui| {
        ui.column()
            .style(glass.w(width).h(height).overflow_hidden())
            .aria_role(Role::Dialog)
            .aria_label("Command palette")
            .children(|ui| {
                palette_input(ui, tokens, palette.query());
                let list_height = (height - 2.0 - 46.0 - 40.0 - f32::from(default)).max(0.0);
                palette_results(ui, tokens, palette, &filtered, default, list_height);
                palette_footer(ui, tokens, empty, default, theme.is_dark(), (width - 2.0).max(0.0), radius - 1.0);
            });
    });
    true
}

fn palette_input(ui: &mut Ui<'_>, tokens: Tokens, query: &str) {
    let (text, color) = if query.is_empty() {
        ("Type a command or search workspaces…", tokens.muted_foreground)
    } else {
        (query, tokens.foreground)
    };
    ui.row().w_fill().h(46.0).px(8.0).gap(16.0).items_center().children(|ui| {
        palette_icon(ui, Icon::Search, 16.0, tokens.icon_muted);
        ui.row().w_fill().gap(2.0).items_center().children(|ui| {
            ui.column().w(1.5).h(18.0).bg(tokens.foreground).children(|_| {});
            ui.text(text).w_fill().text_size(13.0).text_color(color).truncate();
        });
    });
}

const LIST_INSET: f32 = 8.0;
const ROW_HEIGHT: f32 = 28.0;
const GROUP_HEADING_HEIGHT: f32 = 26.0;
const GROUP_GAP: f32 = 8.0;

fn command_group(action: &PaletteAction) -> &'static str {
    if matches!(action.run, PaletteRun::Workspace { .. }) {
        "Workspaces"
    } else {
        "Actions"
    }
}

// On open, stop the clipped scrolling area at the last complete row.
// Preserve the full-height palette with the remainder under this area.
fn palette_list_viewport(actions: &[&PaletteAction], available: f32) -> f32 {
    let mut height = LIST_INSET;
    let mut end_of_row = 0.0;
    let mut previous = None;
    for action in actions {
        let group = command_group(action);
        if previous != Some(group) {
            height += GROUP_HEADING_HEIGHT;
            if previous.is_some() {
                height += GROUP_GAP;
            }
            previous = Some(group);
        }
        height += ROW_HEIGHT;
        if height > available {
            return if end_of_row == 0.0 { available } else { end_of_row };
        }
        end_of_row = height;
    }
    available
}

fn palette_results(
    ui: &mut Ui<'_>,
    tokens: Tokens,
    palette: &mut PaletteState,
    actions: &[&PaletteAction],
    default: bool,
    available: f32,
) {
    if actions.is_empty() {
        ui.column().w_fill().h_fill().p(8.0).children(|ui| {
            ui.text("No results found.")
                .w_fill()
                .text_align(cpui::Align::Center)
                .text_size(12.0)
                .text_color(tokens.muted_foreground);
        });
        return;
    }

    ui.column()
        .w_fill()
        .h_fill()
        .aria_role(Role::ListBox)
        .aria_label("Commands")
        .children(|ui| {
            ui.scroll().w_fill().h(palette_list_viewport(actions, available)).p(LIST_INSET).children(|ui| {
                let mut previous_group = None;
                for (index, action) in actions.iter().enumerate() {
                    let group = command_group(action);
                    if previous_group != Some(group) {
                        if previous_group.is_some() {
                            ui.column().h(GROUP_GAP).children(|_| {});
                        }
                        ui.row().w_fill().h(GROUP_HEADING_HEIGHT).px(8.0).items_center().children(|ui| {
                            ui.text(group)
                                .text_size(12.0)
                                .text_color(tokens.muted_foreground)
                                .when(default, |text| text.font_medium());
                        });
                        previous_group = Some(group);
                    }

                    let icon = match &action.run {
                        PaletteRun::Workspace { .. } => Icon::Monitor,
                        PaletteRun::Settings { .. } => Icon::Settings,
                        PaletteRun::Help => Icon::Info,
                        PaletteRun::Panel { surface } => crate::shell::surface_icon(surface.kind()),
                    };
                    let (_, response) = aria_row(ui, Role::ListBoxOption, &action.label)
                        .w_fill()
                        .h(ROW_HEIGHT)
                        .px(8.0)
                        .gap(8.0)
                        .rounded(4.0)
                        .items_center()
                        .when(index == palette.index(), |row| row.bg(tokens.item_highlight))
                        .hover(|style| style.bg(tokens.foreground.alpha(0.04)))
                        .children_with_response(|ui| {
                            palette_icon(ui, icon, 16.0, tokens.muted_foreground);
                            ui.text(&action.label).w_fill().text_size(13.0).text_color(tokens.foreground).truncate();
                            if matches!(action.run, PaletteRun::Help) && !action.hint.is_empty() {
                                ui.text(&action.hint).text_size(12.0).font_medium()
                                    .text_color(tokens.secondary_foreground);
                            }
                        });
                    if response.hovered() {
                        ui.set_cursor(cpui::CursorIcon::Pointer);
                    }
                    if response.clicked() {
                        palette.pick((*action).clone());
                    }
                }
            });
        });
}

fn palette_footer(
    ui: &mut Ui<'_>,
    tokens: Tokens,
    empty: bool,
    default: bool,
    dark: bool,
    width: f32,
    radius: f32,
) {
    if default {
        ui.column().w_fill().h(1.0).bg(tokens.hairline).children(|_| {});
    }
    let fill = match (dark, default) {
        (true, true) => cpui::Color::hex(0xffffff).alpha(10.0 / 255.0),
        (true, false) => cpui::Color::hex(0xffffff).alpha(8.0 / 255.0),
        (false, true) => tokens.item_highlight,
        (false, false) => tokens.secondary,
    };
    ui.stack().w_fill().h(40.0).overflow_hidden().children(|ui| {
        // Extend the rounded shape above the rectangular footer clip so
        // only its lower corners follow the inside edge of the card.
        ui.canvas(width, 40.0).paint(move |p| {
            p.rounded(cpui::Rect::new(0.0, -radius, width, 40.0 + radius), radius, fill);
        });
        ui.row().w_fill().h(40.0).px(16.0).gap(12.0).items_center().children(|ui| {
            if !empty {
                ui.row().gap(4.0).items_center().children(|ui| {
                    for (key, icon) in [("↑", Icon::ArrowUp), ("↓", Icon::ArrowDown)] {
                        if default {
                            palette_key(ui, tokens, true, |ui| {
                                palette_icon(ui, icon, 12.0, tokens.foreground);
                            });
                        } else {
                            palette_text_key(ui, tokens, false, key);
                        }
                    }
                    ui.text("Navigate").text_size(13.0).text_color(tokens.muted_foreground);
                });
                palette_key_hint(ui, tokens, default, "Enter", "Select");
                ui.spacer();
            }
            palette_key_hint(ui, tokens, default, "Esc", "Close");
        });
    });
}

fn palette_key_hint(ui: &mut Ui<'_>, tokens: Tokens, filled: bool, key: &str, label: &str) {
    ui.row().gap(4.0).items_center().children(|ui| {
        palette_text_key(ui, tokens, filled, key);
        ui.text(label).text_size(13.0).text_color(tokens.muted_foreground);
    });
}

fn palette_text_key(ui: &mut Ui<'_>, tokens: Tokens, filled: bool, key: &str) {
    palette_key(ui, tokens, filled, |ui| {
        ui.text(key).text_size(12.0).font_medium().text_color(tokens.foreground);
    });
}

fn palette_key(ui: &mut Ui<'_>, tokens: Tokens, filled: bool, draw: impl FnOnce(&mut Ui<'_>)) {
    let style = if filled {
        cpui::Style::row().bg(tokens.kbd_bg).px(4.0)
    } else {
        cpui::Style::row().border(1.0, tokens.overlay_border).border_bottom(2.0).px(5.0)
    };
    ui.row()
        .style(style)
        .h(20.0)
        .rounded(4.0)
        .items_center()
        .justify_center()
        .children(draw);
}


fn palette_icon(ui: &mut Ui<'_>, icon: Icon, size: f32, color: cpui::Color) {
    let (strokes, width) = icon.strokes();
    ui.stroke_icon(strokes, width, size, color);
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
