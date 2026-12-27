//! Live settings surface for the `#/settings` route (issue #1605).
//!
//! Port of `src/shell/overlays/SettingsModal.tsx` onto the CPUI shell:
//! the left section nav + search (`SettingsSection::ALL`,
//! `settings_sections_matching`/`setting_search_results` from
//! `crate::settings`), the breadcrumb header with restore-defaults and
//! close, and the seven section pages — General, Appearance,
//! Connections, Terminal, Diagnostics, Integrations, About.
//!
//! Persistence rides the shared [`LocalStorage`] document
//! (`hoxay-cpui-ui-state.json`) under the same `herdr-t3:settings:*`
//! keys the TS store owns, so writes apply live to the rest of the
//! shell through the same per-frame storage reads (`toast_position`,
//! `confirm_close_ws`, `set_terminal_settings`). Machine management
//! goes through the `machine_add`/`machine_remove`/`machine_update`
//! client frames (`MachineDialog.tsx` parity); integrations and the
//! herdr config reload go through correlated `integration.*` /
//! `server.reload_config` RPCs whose `set-`-prefixed results the
//! shell routes back here.

use std::collections::HashMap;

use cpui::accesskit::Role;
use cpui::{IconName, Key, Place, Sizing, Style, Ui};
use protocol_codec::MachineInfo;
use serde_json::{json, Value};

use crate::appearance::{mode_from_storage, AppearanceMode, APPEARANCE_KEY};
use crate::bridge_host::{BridgeHost, RpcResultFrame, LOCAL_MACHINE};
use crate::local_storage::LocalStorage;
use crate::router::{Router, ShellRoute};
use crate::settings::{
    general_settings_json, notifications_settings_json, parse_all, parse_general_settings,
    parse_notifications_settings, parse_terminal_settings, setting_search_results,
    settings_sections_matching, terminal_settings_json, AppSettings, GeneralSettings,
    NotificationPosition, NotificationsSettings, SettingsSection, TerminalSettings,
    GENERAL_DEFAULTS, GENERAL_KEY, NOTIFICATIONS_DEFAULTS, NOTIFICATIONS_KEY, TERMINAL_DEFAULTS,
    TERMINAL_KEY,
};
use crate::sidebar::machine_list;
use crate::tokens::{tokens, Tokens};

/// `ui.dialog` key for the machine add/rename/remove dialog — the
/// shell's Escape guard and `product.rs` consult it so Escape closes
/// the dialog before the settings route itself.
pub const MACHINE_DIALOG_KEY: &str = "settings-machine";

/// `ui.dialog` key for the settings modal itself (issue #1605): the
/// `#/settings` route renders the workspace underneath and floats this
/// surface as a centered dialog — dimmed scrim, Escape/scrim/× close.
/// `product.rs` consults it so the settings-search chord still works
/// while the modal owns input.
pub const SETTINGS_DIALOG_KEY: &str = "settings-route";

/// `rpc_with_id` id prefix for settings-owned calls — `shell.rs`
/// partitions these `rpc_result` frames out of the terminal link
/// passthrough into [`SettingsView::handle_rpc_results`].
pub const RPC_ID_PREFIX: &str = "set-";

/* ------------------------------ state --------------------------------- */

/// `MachineDialogState.mode` — `src/components/dialogs/MachineDialog.tsx`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MachineDialogMode {
    Add,
    Rename,
    Remove,
}

/// The open machine dialog plus its field drafts. Stays populated
/// after close so the dialog's exit fade keeps rendering real
/// content; the next open resets the fields.
#[derive(Debug, Clone)]
struct MachineDialog {
    mode: MachineDialogMode,
    /// Registry machine id for rename/remove (`""` for add).
    machine: String,
    /// Current label — prefills rename, feeds the remove confirm line.
    machine_label: String,
    /// SSH target hint for the remove confirm line.
    machine_target: Option<String>,
    label: String,
    target: String,
    session: String,
    error: Option<String>,
}

impl MachineDialog {
    fn add() -> Self {
        MachineDialog {
            mode: MachineDialogMode::Add,
            machine: String::new(),
            machine_label: String::new(),
            machine_target: None,
            label: String::new(),
            target: String::new(),
            session: String::new(),
            error: None,
        }
    }

    fn for_machine(mode: MachineDialogMode, machine: &MachineInfo) -> Self {
        let mut d = MachineDialog::add();
        d.mode = mode;
        d.machine = machine.id.clone().unwrap_or_default();
        d.machine_label = machine
            .label
            .clone()
            .or_else(|| machine.id.clone())
            .unwrap_or_default();
        d.machine_target = machine.target.clone();
        d.label = d.machine_label.clone();
        d
    }

    fn rename_update(&self) -> Option<(&str, &str)> {
        let label = self.label.trim();
        (!label.is_empty() && label != self.machine_label).then_some((&self.machine, label))
    }
}

/// Button outcome of the machine dialog content — handled after the
/// `dialog_content` borrow ends so submit can touch `view`/`bridge`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DialogAction {
    None,
    Cancel,
    Submit,
}

/// One `integration.list` row — `IntegrationInfo` in
/// `shared/protocol.ts`.
#[derive(Debug, Clone, PartialEq)]
struct IntegrationInfo {
    target: String,
    label: String,
    command: String,
    available: bool,
    state: String,
}

/// Correlated settings RPC — `id` → what the result feeds.
#[derive(Debug, Clone)]
enum PendingRpc {
    /// `integration.list` — the request id already correlates the
    /// result; `integrations_fetched_for` records the target.
    IntegrationList,
    /// `integration.install`/`uninstall` for `target` on `machine`.
    IntegrationMutation { machine: String, target: String },
    /// `server.reload_config` on the local herdr server.
    ConfigReload,
}

/// `ConfigReloadState` — the Diagnostics row's last outcome.
#[derive(Debug, Clone, Default)]
struct ConfigReload {
    loading: bool,
    status: Option<String>,
    diagnostics: Vec<String>,
    error: Option<String>,
}

/// View-side settings state — the TS modal's `useState` bundle.
/// Everything persisted lives in `LocalStorage`; this holds only
/// what cannot be re-derived per frame (search query, the font
/// family's edit draft, the machine dialog, in-flight RPC state).
#[derive(Debug, Default)]
pub struct SettingsView {
    /// Nav search query (`query` in `SettingsModalViewProps`).
    query: String,
    /// One-shot focus request for the search field — the `/`
    /// (`settings.search`) chord and the clear button set it; render
    /// consumes it like `SidebarView::search_focus_requested`.
    search_focus_requested: bool,
    /// Terminal font-family edit draft — bound to the text input;
    /// committed to storage when it diverges (see `sync_font_draft`).
    font_draft: String,
    /// The stored `fontFamily` the draft last mirrored — distinguishes
    /// "user is typing" from "external write (restore defaults)".
    font_committed: String,
    /// `machineDialog` — `None` closed; the registry dialog key owns
    /// Escape/scrim dismissal and `machine_dialog_open` resyncs from
    /// `is_dialog_open` each frame.
    machine_dialog: Option<MachineDialog>,
    machine_dialog_open: bool,
    /// Integrations section (`integrations` slice of
    /// `SettingsSectionState`): `None` list = not yet loaded.
    integrations_machine: Option<String>,
    integrations: Option<Vec<IntegrationInfo>>,
    integrations_loading: bool,
    integrations_error: Option<String>,
    integrations_installing: bool,
    integration_busy: Vec<String>,
    integration_messages: Vec<String>,
    /// Machines whose integration list must be refetched — queued by
    /// mutation results (no bridge handle there) and drained by
    /// `render`, which owns the `rpc_with_id` send.
    integration_refetch: Vec<String>,
    /// Machine the in-flight/last `integration.list` targeted — the
    /// section-open change detector (`useEffect` deps parity).
    integrations_fetched_for: Option<String>,
    /// `server.reload_config` probe state.
    config_reload: ConfigReload,
    /// In-flight correlated RPCs by request id.
    pending: HashMap<String, PendingRpc>,
    next_rpc: u64,
}

impl SettingsView {
    pub fn new() -> Self {
        Self::default()
    }

    /// `/` chord — focus the nav search field next frame.
    pub(crate) fn request_search_focus(&mut self) {
        self.search_focus_requested = true;
    }

    /// Route the shell's `set-`-prefixed `rpc_result` frames here.
    pub(crate) fn handle_rpc_results(&mut self, frames: Vec<RpcResultFrame>) {
        for frame in frames {
            let Some(pending) = self.pending.remove(&frame.id) else {
                continue;
            };
            match pending {
                PendingRpc::IntegrationList => {
                    self.integrations_loading = false;
                    if frame.ok {
                        self.integrations_error = None;
                        self.integrations = Some(parse_integrations(&frame.result));
                    } else {
                        self.integrations_error = Some(
                            frame
                                .error_message()
                                .map(str::to_string)
                                .unwrap_or_else(|| "integration.list failed".to_string()),
                        );
                    }
                }
                PendingRpc::IntegrationMutation { machine, target } => {
                    self.integration_busy.retain(|t| t != &target);
                    if frame.ok {
                        if let Some(messages) = frame
                            .result
                            .as_ref()
                            .and_then(|r| r.get("details"))
                            .and_then(|d| d.get("messages"))
                            .and_then(Value::as_array)
                        {
                            for m in messages.iter().filter_map(Value::as_str) {
                                self.integration_messages.insert(0, m.to_string());
                            }
                            self.integration_messages.truncate(6);
                        }
                    }
                    // herdr's overlay refetches the list after every
                    // mutation — queue it; `render` owns the send.
                    self.integration_refetch.push(machine);
                    if self.integration_busy.is_empty() {
                        self.integrations_installing = false;
                    }
                }
                PendingRpc::ConfigReload => {
                    self.config_reload.loading = false;
                    if frame.ok {
                        let result = frame.result.unwrap_or(Value::Null);
                        self.config_reload.status = result
                            .get("status")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        self.config_reload.diagnostics = result
                            .get("diagnostics")
                            .and_then(Value::as_array)
                            .map(|a| {
                                a.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_string)
                                    .collect()
                            })
                            .unwrap_or_default();
                        self.config_reload.error = None;
                    } else {
                        self.config_reload.error = Some(
                            frame
                                .error_message()
                                .map(str::to_string)
                                .unwrap_or_else(|| "server.reload_config failed".to_string()),
                        );
                    }
                }
            }
        }
    }

    /// The machine the integrations list is bound to — the explicit
    /// pick while it still exists, else local, else the first
    /// registry machine (`effectiveIntegrationMachine` parity).
    fn effective_integration_machine(&self, bridge: &BridgeHost) -> String {
        let machines = machine_list(bridge);
        if let Some(pick) = &self.integrations_machine {
            if machines.iter().any(|m| m.id.as_deref() == Some(pick.as_str())) {
                return pick.clone();
            }
        }
        if machines.iter().any(|m| m.id.as_deref() == Some(LOCAL_MACHINE)) {
            return LOCAL_MACHINE.to_string();
        }
        machines
            .first()
            .and_then(|m| m.id.clone())
            .unwrap_or_else(|| LOCAL_MACHINE.to_string())
    }

    fn next_id(&mut self, kind: &str) -> String {
        self.next_rpc += 1;
        format!("{RPC_ID_PREFIX}{kind}-{}", self.next_rpc)
    }

    /// `integration.list` for `machine` — correlated `rpc_with_id`,
    /// result lands in `handle_rpc_results`.
    fn request_integrations_list(&mut self, bridge: &BridgeHost, machine: &str) {
        if self.integrations_loading {
            return;
        }
        self.integrations_loading = true;
        self.integrations_error = None;
        self.integrations_fetched_for = Some(machine.to_string());
        let id = self.next_id("int-list");
        self.pending.insert(id.clone(), PendingRpc::IntegrationList);
        if bridge
            .rpc_with_id(machine, "integration.list", json!({}), &id)
            .is_err()
        {
            self.pending.remove(&id);
            self.integrations_loading = false;
            self.integrations_error = Some("integration.list could not be sent".to_string());
        }
    }

    /// `integration.install`/`integration.uninstall` for `target`.
    fn request_integration_mutation(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        method: &str,
        target: &str,
    ) {
        let id = self.next_id("int-mut");
        self.pending.insert(
            id.clone(),
            PendingRpc::IntegrationMutation {
                machine: machine.to_string(),
                target: target.to_string(),
            },
        );
        self.integration_busy.push(target.to_string());
        if bridge
            .rpc_with_id(machine, method, json!({ "target": target }), &id)
            .is_err()
        {
            self.pending.remove(&id);
            self.integration_busy.retain(|t| t != target);
            if self.integration_busy.is_empty() {
                self.integrations_installing = false;
            }
        }
    }

    /// `server.reload_config` on the local herdr server.
    fn request_config_reload(&mut self, bridge: &BridgeHost) {
        self.config_reload.loading = true;
        self.config_reload.error = None;
        let id = self.next_id("reload");
        self.pending.insert(id.clone(), PendingRpc::ConfigReload);
        if bridge
            .rpc_with_id(LOCAL_MACHINE, "server.reload_config", json!({}), &id)
            .is_err()
        {
            self.pending.remove(&id);
            self.config_reload.loading = false;
            self.config_reload.error = Some("server.reload_config could not be sent".to_string());
        }
    }

    /// Keep the font-family draft in step with storage: an external
    /// write (restore defaults, another surface) replaces the draft;
    /// a diverging draft is the user's edit and commits to storage —
    /// `set_terminal_settings` pushes it onto live mounts the same
    /// frame it lands.
    fn sync_font_draft(&mut self, storage: &mut LocalStorage) {
        let stored = load_terminal(storage).font_family;
        if stored != self.font_committed {
            self.font_committed = stored.clone();
            self.font_draft = stored;
        } else if self.font_draft != self.font_committed {
            let draft: String = self.font_draft.chars().take(200).collect();
            let mut t = load_terminal(storage);
            t.font_family = draft.clone();
            write_terminal(storage, &t);
            self.font_committed = draft;
        }
    }

    /* ------------------------------ render ----------------------------- */

    /// The settings route body — left nav + search, header, active
    /// section page, and the machine dialog overlay. Called from
    /// `content_region` while `is_settings`.
    pub fn render(
        &mut self,
        ui: &mut Ui<'_>,
        router: &mut Router,
        bridge: &BridgeHost,
        storage: &mut LocalStorage,
        update: &crate::update::UpdateStore,
    ) {
        self.sync_font_draft(storage);
        // Mutation results queued refetches — `render` owns the send
        // because `handle_rpc_results` has no bridge handle.
        let refetch = std::mem::take(&mut self.integration_refetch);
        for machine in refetch {
            self.request_integrations_list(bridge, &machine);
        }
        let section = match router.route() {
            ShellRoute::Settings { section } => SettingsSection::from_route_id(section.as_deref()),
            _ => SettingsSection::General,
        };
        let t = tokens(ui.theme().is_dark());
        let searching = !self.query.trim().is_empty();
        let nav_sections = settings_sections_matching(&self.query);
        let search_results = if searching {
            setting_search_results(&self.query)
        } else {
            Vec::new()
        };
        // Subtle update affordance on the About nav item — staged or
        // newer-tag states only; check progress stays quiet.
        let update_badge = update.snapshot().badge();

        ui.row().w_fill().h_fill().children(|ui| {
            // ---- left nav rail — `w-60` + `bg-sidebar` (global
            // scope), `px-2 pt-2 pb-3` (SettingsModalView parity) ----
            ui.column()
                .w(240.0)
                .h_fill()
                .gap(4.0)
                .bg(t.sidebar_global)
                .px(8.0)
                .pt(8.0)
                .pb(12.0)
                .children(|ui| {
                    // Search — `SidebarInput` analogue; `/` focuses it
                    // (`settings.search`). No `escape_clears` here:
                    // unlike the sidebar, this surface is a route the
                    // product Escape guard closes, and a clears-only
                    // field would swallow every Escape while keeping
                    // focus — the route could never be left by
                    // keyboard. Default Escape semantics blur the
                    // field so the next Escape closes settings.
                    ui.row()
                        .w_fill()
                        .h(32.0)
                        .items_center()
                        .gap(8.0)
                        .px(8.0)
                        .rounded(8.0)
                        .bg(t.field_bg)
                        .border(1.0, t.border)
                        .children(|ui| {
                            ui.icon(IconName::Search)
                                .size(14.0)
                                .text_color(t.sidebar_global_muted_foreground);
                            let input = ui
                                .text_input(&mut self.query)
                                .unstyled()
                                .placeholder("Search settings")
                                .w_fill()
                                .response();
                            if std::mem::take(&mut self.search_focus_requested) {
                                ui.focus(&input);
                            }
                            // `SearchClearButton` — clears the query
                            // and keeps focus in the field.
                            if !self.query.is_empty()
                                && ui
                                    .button("")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Close)
                                    .clicked()
                            {
                                self.query.clear();
                                self.search_focus_requested = true;
                            }
                        });
                    ui.scroll().w_fill().h_fill().children(|ui| {
                        ui.column().w_fill().gap(2.0).children(|ui| {
                            for s in &nav_sections {
                                let active = *s == section && !searching;
                                let row = crate::components::overlay::aria_row(
                                    ui,
                                    Role::Button,
                                    s.label(),
                                )
                                .w_fill()
                                .h(32.0)
                                .items_center()
                                .gap(8.0)
                                .px(8.0)
                                .rounded(8.0)
                                .text_size(13.0)
                                .text_color(if active {
                                    t.sidebar_global_foreground
                                } else {
                                    t.sidebar_global_muted_foreground
                                })
                                .when(active, |el| el.bg(t.sidebar_global_row_selected))
                                .when(!active, |el| {
                                    el.hover(|h| h.bg(t.sidebar_global_row_hover))
                                });
                                let response = row.children_with_response(|ui| {
                                    ui.icon(section_icon(*s))
                                        .size(15.0)
                                        .text_color(if active {
                                            t.sidebar_global_foreground
                                        } else {
                                            t.sidebar_global_muted_foreground
                                        });
                                    ui.text(s.label());
                                    if *s == SettingsSection::About && update_badge {
                                        status_badge(ui, &t, "info", "update");
                                    }
                                });
                                if response.1.clicked() {
                                    self.query.clear();
                                    router.navigate(&Router::settings_hash(Some(s.id())));
                                }
                            }
                            if searching && !search_results.is_empty() {
                                ui.column().w_fill().pt(8.0).gap(2.0).children(|ui| {
                                    for entry in &search_results {
                                        let row = crate::components::overlay::aria_row(
                                            ui,
                                            Role::Button,
                                            entry.label,
                                        )
                                        .w_fill()
                                        .h(28.0)
                                        .items_center()
                                        .px(8.0)
                                        .rounded(6.0)
                                        .text_size(12.0)
                                        .text_color(t.sidebar_global_muted_foreground)
                                        .hover(|h| h.bg(t.sidebar_global_row_hover));
                                    let response = row.children_with_response(|ui| {
                                        ui.text(entry.label);
                                    });
                                    if response.1.clicked() {
                                        self.query.clear();
                                        router.navigate(&Router::settings_hash(Some(
                                            entry.section.id(),
                                        )));
                                    }
                                }
                                });
                            }
                        });
                    });
                });
            // `border-r border-border` — 1px rule between the nav rail
            // and the content column (fixture parity).
            ui.column().w(1.0).h_fill().bg(t.border);

            // ---- right column: header + section page ----
            ui.column()
                .w(Sizing::FILL)
                .min_w(0.0)
                .h_fill()
                .children(|ui| {
                    // Header — `h-12 pl-5 pr-2` breadcrumb row.
                    ui.row()
                        .w_fill()
                        .h(48.0)
                        .items_center()
                        .gap(12.0)
                        .pl(20.0)
                        .pr(8.0)
                        .children(|ui| {
                            ui.text("Settings")
                                .text_size(14.0)
                                .font_medium()
                                .text_color(t.muted_foreground);
                            ui.text("/")
                                .text_size(14.0)
                                .text_color(t.icon_muted);
                            ui.text(section.label())
                                .text_size(14.0)
                                .font_medium()
                                .text_color(t.foreground);
                            ui.spacer();
                            let app_settings = load_app_settings(storage);
                            let appearance_is_system =
                                mode_from_storage(storage) == AppearanceMode::System;
                            if app_settings.differs_from_defaults(appearance_is_system)
                                && ui
                                    .button("Restore app defaults")
                                    .ghost()
                                    .small()
                                    .icon(IconName::RotateCcw)
                                    .clicked()
                            {
                                restore_defaults(storage);
                            }
                            if ui
                                .button("")
                                .ghost()
                                .small()
                                .icon(IconName::Close)
                                .tooltip("Close settings")
                                .clicked()
                            {
                                router.close_settings();
                            }
                        });
                    // `border-b border-border` under the header.
                    ui.column().w_fill().h(1.0).bg(t.border);
                    // Section page — `max-w-4xl mx-auto px-5 sm:px-6
                    // pt-6 pb-12` inside the scroll region.
                    ui.scroll().w_fill().h_fill().children(|ui| {
                        ui.column().w_fill().h_fill().items_center().children(|ui| {
                            ui.column()
                                .w(896.0)
                                .max_w(896.0)
                                .w_fill()
                                .flex_col()
                                .gap(32.0)
                                .px(24.0)
                                .pt(24.0)
                                .pb(48.0)
                                .children(|ui| match section {
                                    SettingsSection::General => {
                                        general_section(ui, storage, &t)
                                    }
                                    SettingsSection::Appearance => {
                                        appearance_section(ui, storage, &t)
                                    }
                                    SettingsSection::Connections => {
                                        connections_section(self, ui, bridge, &t)
                                    }
                                    SettingsSection::Terminal => {
                                        terminal_section(ui, self, storage, &t)
                                    }
                                    SettingsSection::Diagnostics => {
                                        diagnostics_section(self, ui, bridge, &t)
                                    }
                                    SettingsSection::Integrations => {
                                        integrations_section(self, ui, bridge, &t)
                                    }
                                    SettingsSection::About => about_section(ui, &t, update),
                                });
                        });
                    });
                });
        });

        self.render_machine_dialog(ui, bridge);
    }

    /* --------------------------- machine dialog ------------------------ */

    /// `MachineDialog` — add/rename/remove over `machine_*` client
    /// frames, drawn through `ui.dialog_content` like the help/palette
    /// overlays. `machine_dialog_open` is the open *intent* (set by
    /// the row buttons, cleared by Cancel/submit/Escape-scrim); the
    /// dialog registry reports the actual open state each frame.
    fn render_machine_dialog(&mut self, ui: &mut Ui<'_>, bridge: &BridgeHost) {
        match self.draw_machine_dialog(ui) {
            DialogAction::Cancel => {
                self.machine_dialog_open = false;
                ui.close_dialog(MACHINE_DIALOG_KEY);
            }
            DialogAction::Submit => self.submit_machine_dialog(bridge, ui),
            DialogAction::None => {}
        }
    }

    fn draw_machine_dialog(&mut self, ui: &mut Ui<'_>) -> DialogAction {
        if !self.machine_dialog_open {
            self.machine_dialog = None;
        }
        let Some(dialog) = self.machine_dialog.as_mut() else {
            // A dismissal between frames can leave the registry entry open.
            if ui.is_dialog_open(MACHINE_DIALOG_KEY) {
                ui.close_dialog(MACHINE_DIALOG_KEY);
            }
            return DialogAction::None;
        };
        let opening = !ui.is_dialog_open(MACHINE_DIALOG_KEY);
        if opening {
            ui.open_dialog(MACHINE_DIALOG_KEY);
        }
        let theme = ui.theme();
        let open_t = ui.fade("settings-machine-dialog", true);
        let t = tokens(theme.is_dark());
        let style = Style::column()
            .w(440.0)
            .rounded(12.0)
            .border(1.0, t.border)
            .bg(t.card)
            .shadow(12.0, 4.0, t.overlay_shadow)
            .opacity(open_t)
            .offset(0.0, (1.0 - open_t) * 8.0);
        let (title, description) = match dialog.mode {
            MachineDialogMode::Add => (
                "Add machine",
                "Save an SSH endpoint in herdr's machine registry. \
                 herdr machine add may ask for approval in your terminal.",
            ),
            MachineDialogMode::Rename => (
                "Rename machine",
                "The label shown in the sidebar and settings.",
            ),
            MachineDialogMode::Remove => (
                "Remove machine",
                "Removes the saved SSH endpoint from herdr's registry. \
                 Running sessions are disconnected; panes on that \
                 machine are not killed.",
            ),
        };
        let result = ui.dialog_content(
            MACHINE_DIALOG_KEY,
            title,
            Place::Center,
            style,
            t.scrim.alpha(t.scrim.a * open_t),
            |ui| {
                let mut action = DialogAction::None;
                let muted = ui.theme().muted_foreground;
                let foreground = ui.theme().foreground;
                let danger = ui.theme().danger;
                ui.column().w_fill().gap(12.0).children(|ui| {
                    ui.text(description)
                        .text_size(12.0)
                        .text_color(muted);
                    match dialog.mode {
                        MachineDialogMode::Add => {
                            let label_response = ui
                                .text_input(&mut dialog.label)
                                .w_fill()
                                .placeholder("Label (e.g. Workstation)")
                                .aria_label("Machine label")
                                .response();
                            if opening {
                                ui.focus_and_select_all(&label_response);
                            }
                            ui.text_input(&mut dialog.target)
                                .w_fill()
                                .placeholder("Target (user@host or ssh alias)")
                                .aria_label("SSH target");
                            ui.text_input(&mut dialog.session)
                                .w_fill()
                                .placeholder("Remote session (optional)")
                                .aria_label("Remote herdr session");
                        }
                        MachineDialogMode::Rename => {
                            let label_response = ui
                                .text_input(&mut dialog.label)
                                .w_fill()
                                .aria_label("Machine label")
                                .response();
                            if opening {
                                ui.focus_and_select_all(&label_response);
                            } else if label_response.focused()
                                && ui.input().keys.contains(&Key::Enter)
                            {
                                action = DialogAction::Submit;
                            }
                        }
                        MachineDialogMode::Remove => {
                            let target_hint = dialog
                                .machine_target
                                .as_deref()
                                .map(|target| format!(" ({target})"))
                                .unwrap_or_default();
                            ui.text(format!(
                                "Remove {}{}?",
                                dialog.machine_label, target_hint
                            ))
                            .text_size(14.0)
                            .text_color(foreground);
                        }
                    }
                    if let Some(err) = &dialog.error {
                        ui.text(err)
                            .text_size(12.0)
                            .text_color(danger);
                    }
                    ui.row().w_fill().justify_end().gap(8.0).pt(4.0).children(|ui| {
                        if ui.button("Cancel").ghost().small().clicked() {
                            action = DialogAction::Cancel;
                        }
                        let confirm_label = match dialog.mode {
                            MachineDialogMode::Add => "Add machine",
                            MachineDialogMode::Rename => "Rename",
                            MachineDialogMode::Remove => "Remove",
                        };
                        let confirm = if dialog.mode == MachineDialogMode::Remove {
                            ui.button(confirm_label).small().danger()
                        } else {
                            ui.button(confirm_label).small().primary()
                        };
                        if confirm.clicked() {
                            action = DialogAction::Submit;
                        }
                    });
                });
                action
            },
        );
        // Escape/scrim dismissal skips the content closure.
        result.unwrap_or(DialogAction::Cancel)
    }

    /// Dialog submit — `MachineDialog.submit` parity: validate, send
    /// the `machine_*` frame, close on success.
    fn submit_machine_dialog(&mut self, bridge: &BridgeHost, ui: &mut Ui<'_>) {
        let Some(dialog) = self.machine_dialog.as_mut() else {
            return;
        };
        match dialog.mode {
            MachineDialogMode::Add => {
                let label = dialog.label.trim().to_string();
                let target = dialog.target.trim().to_string();
                if label.is_empty() || target.is_empty() {
                    dialog.error = Some("Label and target are required.".to_string());
                    return;
                }
                let session = dialog.session.trim().to_string();
                bridge.machine_add(&label, &target, (!session.is_empty()).then_some(session.as_str()));
            }
            MachineDialogMode::Rename => {
                if let Some((machine, label)) = dialog.rename_update() {
                    bridge.machine_update(machine, Some(label), None);
                }
            }
            MachineDialogMode::Remove => {
                bridge.machine_remove(&dialog.machine);
            }
        }
        ui.close_dialog(MACHINE_DIALOG_KEY);
        self.machine_dialog = None;
        self.machine_dialog_open = false;
    }
}

/* --------------------------- storage helpers -------------------------- */

fn load_terminal(storage: &LocalStorage) -> TerminalSettings {
    storage
        .get_json(TERMINAL_KEY)
        .and_then(|v| v.as_object().cloned())
        .map(|m| parse_terminal_settings(&m))
        .unwrap_or_else(|| TERMINAL_DEFAULTS.clone())
}

fn load_general(storage: &LocalStorage) -> GeneralSettings {
    storage
        .get_json(GENERAL_KEY)
        .and_then(|v| v.as_object().cloned())
        .map(|m| parse_general_settings(&m))
        .unwrap_or_else(|| GENERAL_DEFAULTS.clone())
}

fn load_notifications(storage: &LocalStorage) -> NotificationsSettings {
    storage
        .get_json(NOTIFICATIONS_KEY)
        .and_then(|v| v.as_object().cloned())
        .map(|m| parse_notifications_settings(&m))
        .unwrap_or_else(|| NOTIFICATIONS_DEFAULTS.clone())
}

fn load_app_settings(storage: &LocalStorage) -> AppSettings {
    parse_all(
        storage.get_json(TERMINAL_KEY).as_ref(),
        storage.get_json(GENERAL_KEY).as_ref(),
        storage.get_json(NOTIFICATIONS_KEY).as_ref(),
    )
}

fn write_terminal(storage: &mut LocalStorage, t: &TerminalSettings) {
    storage.set_json(TERMINAL_KEY, terminal_settings_json(t));
}

fn write_general(storage: &mut LocalStorage, g: &GeneralSettings) {
    storage.set_json(GENERAL_KEY, general_settings_json(g));
}

fn write_notifications(storage: &mut LocalStorage, n: &NotificationsSettings) {
    storage.set_json(NOTIFICATIONS_KEY, notifications_settings_json(n));
}

/// `restoreDefaults` — terminal + general + appearance reset (the TS
/// button also calls `setAppearanceMode("system")`); notifications
/// stay, matching `AppSettings::restore_defaults`.
fn restore_defaults(storage: &mut LocalStorage) {
    storage.set_json(
        TERMINAL_KEY,
        terminal_settings_json(&TERMINAL_DEFAULTS),
    );
    storage.set_json(GENERAL_KEY, general_settings_json(&GENERAL_DEFAULTS));
    storage.set_json(APPEARANCE_KEY, json!(AppearanceMode::System.as_storage()));
}

/* ------------------------------ small parts --------------------------- */

fn section_icon(section: SettingsSection) -> IconName {
    match section {
        SettingsSection::General => IconName::Settings,
        SettingsSection::Appearance => IconName::Palette,
        SettingsSection::Connections => IconName::Server,
        SettingsSection::Terminal => IconName::Terminal,
        SettingsSection::Diagnostics => IconName::Wrench,
        SettingsSection::Integrations => IconName::Modules,
        SettingsSection::About => IconName::Info,
    }
}

/// `border-transparent` — a real 1px border that paints nothing.
const TRANSPARENT: cpui::Color = cpui::Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 0.0,
};

/// `StatusBadge` (size sm) — the badge look from
/// `components/feedback/badge.tsx` inlined for the settings rows.
fn status_badge(ui: &mut Ui<'_>, t: &Tokens, status: &str, label: &str) {
    let (bg, fg, border) = match status {
        "ok" | "success" => (Some(t.success.alpha(0.16)), t.success_foreground, TRANSPARENT),
        "info" => (Some(t.info.alpha(0.16)), t.info_foreground, TRANSPARENT),
        "warning" => (Some(t.warning.alpha(0.16)), t.warning_foreground, TRANSPARENT),
        "error" => (
            Some(t.destructive.alpha(0.16)),
            t.destructive_foreground,
            TRANSPARENT,
        ),
        _ => (None, t.muted_foreground, t.border),
    };
    let row = ui
        .row()
        .h(16.0)
        .min_w(16.0)
        .px(6.0)
        .gap(4.0)
        .rounded(4.0)
        .border(1.0, border)
        .items_center()
        .justify_center()
        .text_size(10.0)
        .text_color(fg);
    let row = match bg {
        Some(bg) => row.bg(bg),
        None => row,
    };
    row.children(|ui| {
        ui.text(label).font_medium();
    });
}

/// `machineStatusBadge` — the badge variant for a machine status.
fn machine_status(status: Option<&str>) -> &'static str {
    match status {
        Some("online") => "ok",
        Some("offline") | Some("unreachable") | Some("error") => "error",
        Some("connecting") | Some("reconnecting") => "warning",
        _ => "neutral",
    }
}

/// `machineConnectAction` — `(label, action)`; `None` for the local
/// machine and disabled entries.
fn machine_connect_action(m: &MachineInfo) -> Option<(&'static str, &'static str)> {
    let kind = m.kind.as_deref().unwrap_or("");
    let id = m.id.as_deref().unwrap_or("");
    if kind == "local" || id == LOCAL_MACHINE {
        return None;
    }
    let status = m.status.as_deref().unwrap_or("");
    if matches!(status, "online" | "connecting" | "reconnecting") {
        return Some(("Disconnect", "disconnect"));
    }
    if m.enabled == Some(false) {
        return None;
    }
    if status == "offline" {
        Some(("Connect", "connect"))
    } else {
        Some(("Reconnect", "connect"))
    }
}

/// `SettingsRow` — label + optional description left, controls right.
/// Interactive controls whose visible label lives in the row's text
/// column get `.aria_label` (the `ui.switch(&mut v, "")` pattern).
fn settings_row(
    ui: &mut Ui<'_>,
    t: &Tokens,
    label: &str,
    description: Option<&str>,
    controls: impl FnOnce(&mut Ui<'_>),
) {
    ui.row()
        .w_fill()
        .px(16.0)
        .py(12.0)
        .gap(16.0)
        .items_center()
        .children(|ui| {
            ui.column()
                .w(Sizing::FILL)
                .min_w(0.0)
                .gap(4.0)
                .children(|ui| {
                ui.text(label).text_sm().font_medium().text_color(t.foreground);
                if let Some(desc) = description {
                    ui.text(desc).text_size(12.0).text_color(t.muted_foreground);
                }
            });
            ui.row().gap(8.0).items_center().children(controls);
        });
}

/// Hairline between rows inside a section card — the
/// `*:not-first:border-t` contract.
fn section_gap(ui: &mut Ui<'_>, t: &Tokens) {
    ui.row().w_fill().h(1.0).bg(t.border);
}

/// `section_heading` — the 16px medium title row with an optional
/// trailing action. Sequential with [`section_card`] so closures
/// never hold `&mut` view state at the same time.
fn section_heading(
    ui: &mut Ui<'_>,
    t: &Tokens,
    title: &str,
    action: impl FnOnce(&mut Ui<'_>),
) {
    ui.row()
        .w_fill()
        .min_h(28.0)
        .items_center()
        .justify_between()
        .px(16.0)
        .children(|ui| {
            ui.text(title)
                .text_size(16.0)
                .font_medium()
                .text_color(t.foreground);
            action(ui);
        });
}

/// `section_card` — the bordered rounded card; `first` tracks
/// whether a hairline separator is owed before each row.
fn section_card(
    ui: &mut Ui<'_>,
    t: &Tokens,
    rows: impl FnOnce(&mut Ui<'_>, &mut bool),
) {
    ui.column()
        .w_fill()
        .rounded(12.0)
        .border(1.0, t.border)
        .bg(t.card)
        .children(|ui| {
            let mut first = true;
            rows(ui, &mut first);
        });
}

/// Row wrapper that draws the hairline before every row after the
/// first — keeps section bodies readable.
fn srow(
    ui: &mut Ui<'_>,
    t: &Tokens,
    first: &mut bool,
    label: &str,
    description: Option<&str>,
    controls: impl FnOnce(&mut Ui<'_>),
) {
    if !*first {
        section_gap(ui, t);
    }
    *first = false;
    settings_row(ui, t, label, description, controls);
}

/* ------------------------------- sections ------------------------------ */

fn general_section(ui: &mut Ui<'_>, storage: &mut LocalStorage, t: &Tokens) {
    ui.column().w_fill().gap(32.0).children(|ui| {
        section_heading(ui, t, "Application", |_| {});
        section_card(ui, t, |ui, first| {
            // Launch at login — the CPUI host has no desktop login-item
            // bridge; `loginItem === null` renders the disabled row
            // with the "desktop app" description (TS parity).
            srow(
                ui,
                t,
                first,
                "Launch at login",
                Some("Available in the desktop app."),
                |ui| {
                    let mut on = false;
                    ui.switch(&mut on, "")
                        .aria_label("Launch at login")
                        .disabled(true);
                },
            );
            let mut confirm = load_general(storage).confirm_close_workspace;
            srow(
                ui,
                t,
                first,
                "Confirm before closing workspace",
                Some("Ask before closing a workspace that still has panes."),
                |ui| {
                    if ui
                        .switch(&mut confirm, "")
                        .aria_label("Confirm before closing workspace")
                        .changed()
                    {
                        let mut g = load_general(storage);
                        g.confirm_close_workspace = confirm;
                        write_general(storage, &g);
                    }
                },
            );
        });
        section_heading(ui, t, "Notifications", |_| {});
        section_card(ui, t, |ui, first| {
            let position = load_notifications(storage).position;
            srow(
                ui,
                t,
                first,
                "Notification position",
                Some(
                    "Where in-app notices stack. Top positions stay clear of the window titlebar.",
                ),
                |ui| {
                    let options: Vec<(NotificationPosition, &'static str)> =
                        NotificationPosition::ALL.iter().map(|p| (*p, p.label())).collect();
                    let mut value = position;
                    if ui
                        .select(&mut value, &options)
                        .w(144.0)
                        .aria_label("Notification position")
                        .changed()
                    {
                        let mut n = load_notifications(storage);
                        n.position = value;
                        write_notifications(storage, &n);
                    }
                },
            );
        });
    });
}

fn appearance_section(ui: &mut Ui<'_>, storage: &mut LocalStorage, t: &Tokens) {
    ui.column().w_fill().gap(32.0).children(|ui| {
        // Theme tiles — `ThemeModeTiles` parity: four selectable
        // cards writing `herdr-t3:appearance` directly.
        ui.column().w_fill().gap(10.0).px(16.0).children(|ui| {
            ui.text("Theme")
                .text_size(16.0)
                .font_medium()
                .text_color(t.foreground);
            ui.row().w_fill().gap(8.0).children(|ui| {
                for mode in [
                    AppearanceMode::System,
                    AppearanceMode::Light,
                    AppearanceMode::Dark,
                    AppearanceMode::Ghostty,
                ] {
                    appearance_tile(ui, storage, mode);
                }
            });
        });
        section_heading(ui, t, "Terminal", |_| {});
        section_card(ui, t, |ui, first| {
            let appearance = mode_from_storage(storage);
            srow(
                ui,
                t,
                first,
                "Ghostty theme sync",
                Some(
                    "Interface and terminal colors follow your Ghostty configuration.",
                ),
                |ui| {
                    let mut on = appearance == AppearanceMode::Ghostty;
                    if ui
                        .switch(&mut on, "")
                        .aria_label("Ghostty theme sync")
                        .changed()
                    {
                        storage.set_json(
                            APPEARANCE_KEY,
                            json!(if on {
                                AppearanceMode::Ghostty.as_storage()
                            } else {
                                AppearanceMode::System.as_storage()
                            }),
                        );
                    }
                },
            );
        });
    });
}

/// One `ThemeModeTiles` tile — selected state ring + label.
fn appearance_tile(ui: &mut Ui<'_>, storage: &mut LocalStorage, mode: AppearanceMode) {
    let t = tokens(ui.theme().is_dark());
    let current = mode_from_storage(storage);
    let selected = current == mode;
    let (label, glyph_icon) = match mode {
        AppearanceMode::System => ("System", IconName::Monitor),
        AppearanceMode::Light => ("Light", IconName::Sun),
        AppearanceMode::Dark => ("Dark", IconName::Moon),
        AppearanceMode::Ghostty => ("Ghostty", IconName::Terminal),
    };
    let row = crate::components::overlay::aria_row(ui, Role::Button, label)
        .w(96.0)
        .h(64.0)
        .flex_col()
        .items_center()
        .justify_center()
        .gap(6.0)
        .rounded(12.0)
        .border(1.0, if selected { t.primary } else { t.border })
        .bg(if selected { t.control_bg } else { t.card })
        .when(!selected, |el| el.hover(|s| s.bg(t.control_bg)));
    let (_, response) = row.children_with_response(|ui| {
        ui.icon(glyph_icon)
            .size(18.0)
            .text_color(if selected {
                t.foreground
            } else {
                t.muted_foreground
            });
        ui.text(label).text_size(12.0).text_color(t.foreground);
    });
    if response.hovered() {
        ui.set_cursor(cpui::CursorIcon::Pointer);
    }
    if response.clicked() {
        storage.set_json(APPEARANCE_KEY, json!(mode.as_storage()));
    }
}

/* ------------------------------ connections ---------------------------- */

fn connections_section(
    view: &mut SettingsView,
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    t: &Tokens,
) {
    let machines = machine_list(bridge);
    section_heading(ui, t, "Machines", |ui| {
        if ui
            .button("Add machine")
            .ghost()
            .small()
            .icon(IconName::Plus)
            .clicked()
        {
            view.machine_dialog = Some(MachineDialog::add());
            view.machine_dialog_open = true;
        }
    });
    section_card(ui, t, |ui, _first| {
        ui.row().w_fill().px(16.0).pt(12.0).pb(8.0).children(|ui| {
            ui.text("SSH endpoints and the local session hoxay can attach to.")
                .text_size(12.0)
                .text_color(t.muted_foreground);
        });
        let mut first = false;
        for machine in &machines {
            machine_row(ui, view, bridge, machine, t, &mut first);
        }
        if machines.is_empty() {
            ui.row().w_fill().px(16.0).pb(12.0).children(|ui| {
                ui.text("No machines configured yet.")
                    .text_size(12.0)
                    .text_color(t.muted_foreground);
            });
        }
    });
}

fn machine_row(
    ui: &mut Ui<'_>,
    view: &mut SettingsView,
    bridge: &BridgeHost,
    machine: &MachineInfo,
    t: &Tokens,
    first: &mut bool,
) {
    if !*first {
        section_gap(ui, t);
    }
    *first = false;
    let id = machine.id.clone().unwrap_or_default();
    let label = machine
        .label
        .clone()
        .or_else(|| machine.id.clone())
        .unwrap_or_else(|| id.clone());
    let kind = machine.kind.as_deref().unwrap_or("");
    let is_ssh = kind == "ssh" || (!id.is_empty() && id != LOCAL_MACHINE && kind != "local");
    let description = machine
        .detail
        .clone()
        .or_else(|| {
            if kind == "local" || id == LOCAL_MACHINE {
                Some("This machine".to_string())
            } else {
                let joined = [machine.target.clone(), machine.session.clone()]
                    .into_iter()
                    .flatten()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                (!joined.is_empty()).then_some(joined)
            }
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "SSH endpoint".to_string());
    let status_label = machine.status.clone().unwrap_or_else(|| "unknown".to_string());
    let badge_label = match &machine.version {
        Some(v) => format!("{status_label} · herdr {v}"),
        None => status_label,
    };
    let badge_status = machine_status(machine.status.as_deref());

    // Clone the machine for the context-menu closures — the row
    // renders before the menu items dispatch.
    let machine_for_menu = machine.clone();
    let machine_for_connect = machine.clone();

    settings_row(ui, t, &label, Some(&description), |ui| {
        status_badge(ui, t, badge_status, &badge_label);
        if let Some((action_label, action)) = machine_connect_action(&machine_for_connect) {
            if ui.button(action_label).small().ghost().clicked() {
                let id = machine_for_connect.id.clone().unwrap_or_default();
                if action == "disconnect" {
                    bridge.machine_disconnect(&id);
                } else {
                    bridge.machine_connect(&id);
                }
            }
        }
        if is_ssh {
            let enable_label = if machine_for_menu.enabled == Some(false) {
                "Enable"
            } else {
                "Disable"
            };
            let trigger = ui
                .button("")
                .ghost()
                .small()
                .icon(IconName::More)
                .response();
            ui.context_menu(&trigger).children(|ui| {
                if ui.menu_item("Rename…").clicked() {
                    view.machine_dialog = Some(MachineDialog::for_machine(
                        MachineDialogMode::Rename,
                        &machine_for_menu,
                    ));
                    view.machine_dialog_open = true;
                }
                if ui.menu_item(enable_label).clicked() {
                    let id = machine_for_menu.id.clone().unwrap_or_default();
                    bridge.machine_update(
                        &id,
                        None,
                        Some(machine_for_menu.enabled != Some(false)),
                    );
                }
                ui.menu_separator();
                if ui.menu_item("Remove…").clicked() {
                    view.machine_dialog = Some(MachineDialog::for_machine(
                        MachineDialogMode::Remove,
                        &machine_for_menu,
                    ));
                    view.machine_dialog_open = true;
                }
            });
        }
    });
}

/* -------------------------------- terminal ----------------------------- */

fn terminal_section(
    ui: &mut Ui<'_>,
    view: &mut SettingsView,
    storage: &mut LocalStorage,
    t: &Tokens,
) {
    section_heading(ui, t, "Terminal", |_| {});
    section_card(ui, t, |ui, first| {
        // Font family — draft-bound text input; `sync_font_draft`
        // commits divergence to storage (which `set_terminal_settings`
        // pushes onto live mounts the same frame it lands).
        srow(
            ui,
            t,
            first,
            "Font",
            Some("Terminal font family; empty uses the app monospace stack."),
            |ui| {
                ui.text_input(&mut view.font_draft)
                    .w(224.0)
                    .placeholder("SF Mono, Menlo, monospace")
                    .aria_label("Terminal font family");
            },
        );
        let mut font_size = load_terminal(storage).font_size;
        srow(
            ui,
            t,
            first,
            "Font size",
            Some("Base terminal size in pixels."),
            |ui| {
                if ui
                    .number_input(&mut font_size, 8.0..=32.0)
                    .step(0.5)
                    .decimals(1)
                    .w(96.0)
                    .aria_label("Terminal font size")
                    .changed()
                {
                    let mut term = load_terminal(storage);
                    term.font_size = font_size;
                    write_terminal(storage, &term);
                }
            },
        );
        let line_height = load_terminal(storage).line_height;
        srow(
            ui,
            t,
            first,
            "Line height",
            Some("Cell height as a multiple of the font size."),
            |ui| {
                let options: Vec<(i8, &'static str)> = vec![
                    (0, "Auto"),
                    (1, "1.15×"),
                    (2, "1.3×"),
                    (3, "1.5×"),
                ];
                let lh_values = [None, Some(1.15), Some(1.3), Some(1.5)];
                let index = lh_values
                    .iter()
                    .position(|v| *v == line_height)
                    .unwrap_or(0) as i8;
                let mut value = index;
                if ui
                    .select(&mut value, &options)
                    .w(128.0)
                    .aria_label("Line height")
                    .changed()
                {
                    let mut term = load_terminal(storage);
                    term.line_height = lh_values
                        .get(value.max(0) as usize)
                        .copied()
                        .flatten();
                    write_terminal(storage, &term);
                }
            },
        );
        let mut scrollback = load_terminal(storage).scrollback_lines.min(u32::MAX as u64) as u32;
        srow(
            ui,
            t,
            first,
            "Scrollback lines",
            Some("Lines of history kept per pane; applies to open panes immediately."),
            |ui| {
                if ui
                    .number_input(&mut scrollback, 100..=100_000)
                    .step(100)
                    .w(96.0)
                    .aria_label("Terminal scrollback lines")
                    .changed()
                {
                    let mut term = load_terminal(storage);
                    term.scrollback_lines = scrollback as u64;
                    write_terminal(storage, &term);
                }
            },
        );
        let mut copy_on_select = load_terminal(storage).copy_on_select;
        srow(
            ui,
            t,
            first,
            "Copy on select",
            Some(
                "Copy a finished text selection to the clipboard automatically. Applies to open panes immediately.",
            ),
            |ui| {
                if ui
                    .switch(&mut copy_on_select, "")
                    .aria_label("Copy on select")
                    .changed()
                {
                    let mut term = load_terminal(storage);
                    term.copy_on_select = copy_on_select;
                    write_terminal(storage, &term);
                }
            },
        );
    });
}

/* ------------------------------ diagnostics ---------------------------- */

fn diagnostics_section(
    view: &mut SettingsView,
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    t: &Tokens,
) {
    let connection = bridge.bridge_connection();
    let (conn_badge, conn_label) = match connection {
        "open" => ("ok", "Connected"),
        "connecting" => ("warning", "Connecting"),
        _ => ("error", "Disconnected"),
    };
    let local_status = machine_list(bridge)
        .iter()
        .find(|m| m.id.as_deref() == Some(LOCAL_MACHINE))
        .and_then(|m| m.status.clone());
    let herdr_reachable = local_status.as_deref() == Some("online") || bridge.bridge_ready();
    let identity = crate::identity::current();
    let display = identity
        .get("display")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(crate::identity::display_version);

    section_heading(ui, t, "Diagnostics", |_| {});
    section_card(ui, t, |ui, first| {
        srow(ui, t, first, "Bridge", Some("herdr RPC connection state."), |ui| {
            status_badge(ui, t, conn_badge, conn_label);
        });
        let herdr_desc = if herdr_reachable {
            "Reachable".to_string()
        } else {
            match &local_status {
                Some(s) => format!("Status: {s}"),
                None => "Checking…".to_string(),
            }
        };
        let herdr_badge = if herdr_reachable { "ok" } else { "error" };
        let herdr_label = if herdr_reachable {
            "Online".to_string()
        } else {
            local_status.clone().unwrap_or_else(|| "Unknown".to_string())
        };
        srow(ui, t, first, "Herdr", Some(&herdr_desc), |ui| {
            status_badge(ui, t, herdr_badge, &herdr_label);
        });
        srow(
            ui,
            t,
            first,
            "Terminal engine",
            Some("Native libghostty-vt cell-grid core."),
            |ui| {
                status_badge(ui, t, "ok", "Ready");
            },
        );
        srow(
            ui,
            t,
            first,
            "App version",
            Some("Build identity for support."),
            |ui| {
                ui.text(display)
                    .text_size(12.0)
                    .text_color(t.muted_foreground);
            },
        );
        let reload_loading = view.config_reload.loading;
        let reload_error = view.config_reload.error.is_some()
            || view.config_reload.status.as_deref() == Some("failed");
        let reload_partial = view.config_reload.status.as_deref() == Some("partial");
        let reload_applied = view.config_reload.status.as_deref() == Some("applied");
        let (reload_badge, reload_label) = if reload_loading {
            ("neutral", "Reloading…".to_string())
        } else if reload_error {
            ("error", "Error".to_string())
        } else if reload_partial {
            ("warning", "partial".to_string())
        } else if reload_applied {
            ("ok", "applied".to_string())
        } else {
            ("neutral", "Idle".to_string())
        };
        let reload_label_owned = reload_label.clone();
        srow(
            ui,
            t,
            first,
            "Reload herdr config",
            Some("Re-read herdr server configuration from disk and apply it live."),
            |ui| {
                status_badge(ui, t, reload_badge, &reload_label_owned);
                if ui
                    .button("Reload")
                    .ghost()
                    .small()
                    .disabled(reload_loading)
                    .clicked()
                {
                    view.request_config_reload(bridge);
                }
            },
        );
        if view.config_reload.error.is_some() || !view.config_reload.diagnostics.is_empty() {
            ui.column().w_fill().px(16.0).py(10.0).gap(4.0).children(|ui| {
                if let Some(err) = &view.config_reload.error {
                    ui.text(err).text_size(12.0).text_color(t.destructive);
                }
                for line in view.config_reload.diagnostics.iter().take(6) {
                    ui.text(line).text_size(12.0).text_color(t.muted_foreground);
                }
            });
        }
    });
}

/* ------------------------------ integrations --------------------------- */

fn integrations_section(
    view: &mut SettingsView,
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    t: &Tokens,
) {
    let machines = machine_list(bridge);
    let effective_machine = view.effective_integration_machine(bridge);
    let list = view.integrations.clone().unwrap_or_default();
    let needs_install = list.iter().filter(|i| integration_needs_install(i)).count();
    let installing = view.integrations_installing;
    let loading = view.integrations_loading;
    let has_list = view.integrations.is_some();
    let error = view.integrations_error.clone();

    section_heading(ui, t, "Agent integrations", |ui| {
        ui.row().gap(8.0).items_center().children(|ui| {
            if machines.len() > 1 {
                let options: Vec<(String, String)> = machines
                    .iter()
                    .map(|m| {
                        (
                            m.id.clone().unwrap_or_default(),
                            m.label.clone().or_else(|| m.id.clone()).unwrap_or_default(),
                        )
                    })
                    .collect();
                let mut value = effective_machine.clone();
                if ui
                    .select(&mut value, &options)
                    .w(144.0)
                    .aria_label("Integration host machine")
                    .changed()
                    && value != effective_machine
                {
                    view.integrations_machine = Some(value.clone());
                    view.request_integrations_list(bridge, &value);
                }
            }
            if ui
                .button("Refresh")
                .ghost()
                .small()
                .icon(IconName::Refresh)
                .disabled(loading)
                .clicked()
            {
                view.request_integrations_list(bridge, &effective_machine);
            }
            if ui
                .button(if installing {
                    "Installing…"
                } else {
                    "Install recommended"
                })
                .small()
                .primary()
                .disabled(installing || needs_install == 0)
                .clicked()
            {
                view.integrations_installing = true;
                for info in list.iter().filter(|i| integration_needs_install(i)) {
                    view.request_integration_mutation(
                        bridge,
                        &effective_machine,
                        "integration.install",
                        &info.target,
                    );
                }
                if needs_install == 0 {
                    view.integrations_installing = false;
                }
            }
        });
    });
    section_card(ui, t, |ui, first| {
        // First sight of the section (or a machine change) — the
        // `useEffect` fetch parity; runs every visible frame, the
        // request itself is change/`loading`-gated.
        maybe_request_integrations(view, bridge, &effective_machine, has_list, loading);
        if let Some(err) = &error {
            ui.row().w_fill().px(16.0).py(12.0).children(|ui| {
                ui.text(err).text_size(14.0).text_color(t.destructive);
            });
        } else if loading && !has_list {
            ui.row().w_fill().px(16.0).py(12.0).children(|ui| {
                ui.text("Loading integrations…")
                    .text_size(14.0)
                    .text_color(t.muted_foreground);
            });
        } else if list.is_empty() {
            ui.row().w_fill().px(16.0).py(12.0).children(|ui| {
                ui.text("No integration targets available")
                    .text_size(14.0)
                    .text_color(t.muted_foreground);
            });
        } else {
            for info in &list {
                integration_row(ui, view, bridge, info, &effective_machine, t, first);
            }
        }
        if !view.integration_messages.is_empty() {
            section_gap(ui, t);
            for (i, message) in view.integration_messages.iter().take(6).enumerate() {
                if i > 0 {
                    section_gap(ui, t);
                }
                ui.row().w_fill().px(16.0).py(4.0).children(|ui| {
                    ui.text(message)
                        .text_size(12.0)
                        .text_color(t.muted_foreground);
                });
            }
        }
    });
}

/// Section-open fetch trigger — fires `integration.list` once per
/// effective machine (the TS `useEffect` deps parity), plus a retry
/// when the section has no list, nothing in flight and no error.
/// Called from the card body so it runs every frame the section is
/// visible.
fn maybe_request_integrations(
    view: &mut SettingsView,
    bridge: &BridgeHost,
    machine: &str,
    has_list: bool,
    loading: bool,
) {
    let needed = view.integrations_fetched_for.as_deref() != Some(machine)
        || (!has_list && !loading && view.integrations_error.is_none());
    if needed {
        view.request_integrations_list(bridge, machine);
    }
}

fn integration_row(
    ui: &mut Ui<'_>,
    view: &mut SettingsView,
    bridge: &BridgeHost,
    info: &IntegrationInfo,
    machine: &str,
    t: &Tokens,
    first: &mut bool,
) {
    if !*first {
        section_gap(ui, t);
    }
    *first = false;
    let (badge, badge_label) = match info.state.as_str() {
        "current" => ("ok", "Installed".to_string()),
        "outdated" => ("warning", "Update available".to_string()),
        "not_installed" if info.available => ("info", "Available".to_string()),
        _ => ("neutral", "Not found".to_string()),
    };
    let description = format!(
        "{} · {}",
        info.command,
        if info.available {
            "agent CLI detected"
        } else {
            "agent CLI not found on this host"
        }
    );
    let target = info.target.clone();
    let needs = integration_needs_install(info);
    let is_current = info.state == "current";
    let busy = view.integration_busy.iter().any(|t| t == &target);
    let installing = view.integrations_installing;
    let machine_owned = machine.to_string();
    settings_row(ui, t, &info.label, Some(&description), move |ui| {
        status_badge(ui, t, badge, &badge_label);
        if needs {
            let label = if busy {
                "…"
            } else if info.state == "outdated" {
                "Update"
            } else {
                "Install"
            };
            if ui
                .button(label)
                .small()
                .ghost()
                .disabled(busy || installing)
                .clicked()
            {
                view.request_integration_mutation(
                    bridge,
                    &machine_owned,
                    "integration.install",
                    &target,
                );
            }
        } else if is_current && ui.button(if busy { "…" } else { "Uninstall" }).small().ghost().disabled(busy).clicked()
        {
            view.request_integration_mutation(
                bridge,
                &machine_owned,
                "integration.uninstall",
                &target,
            );
        }
    });
}

fn integration_needs_install(info: &IntegrationInfo) -> bool {
    info.state == "outdated" || (info.available && info.state == "not_installed")
}

/// `integration.list` result → rows (`{integrations: [...]}`).
fn parse_integrations(result: &Option<Value>) -> Vec<IntegrationInfo> {
    result
        .as_ref()
        .and_then(|r| r.get("integrations"))
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| {
                    let target = v.get("target")?.as_str()?.to_string();
                    Some(IntegrationInfo {
                        label: v
                            .get("label")
                            .and_then(Value::as_str)
                            .unwrap_or(&target)
                            .to_string(),
                        command: v
                            .get("command")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        available: v
                            .get("available")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        state: v
                            .get("state")
                            .and_then(Value::as_str)
                            .unwrap_or("not_installed")
                            .to_string(),
                        target,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/* --------------------------------- about -------------------------------- */

fn about_section(ui: &mut Ui<'_>, t: &Tokens, update: &crate::update::UpdateStore) {
    let identity = crate::identity::current();
    let display = identity
        .get("display")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(crate::identity::display_version);
    section_heading(ui, t, "About", |_| {});
    section_card(ui, t, |ui, first| {
        srow(
            ui,
            t,
            first,
            "hoxay",
            Some("A personal GUI client for herdr."),
            |ui| {
                ui.text(display)
                    .text_size(12.0)
                    .text_color(t.muted_foreground);
            },
        );
        srow(
            ui,
            t,
            first,
            "Design system",
            Some("UI primitives and tokens from T3 Code (MIT)."),
            |ui| {
                ui.text("T3 Code")
                    .text_size(14.0)
                    .text_color(t.muted_foreground);
            },
        );
        srow(
            ui,
            t,
            first,
            "Terminal engine",
            Some("libghostty-vt compiled to WASM (MIT)."),
            |ui| {
                ui.text("Ghostty")
                    .text_size(14.0)
                    .text_color(t.muted_foreground);
            },
        );
        srow(
            ui,
            t,
            first,
            "License",
            Some("hoxay is MIT licensed; third-party notices in THIRD_PARTY_NOTICES.md."),
            |ui| {
                ui.text("MIT")
                    .text_size(14.0)
                    .text_color(t.muted_foreground);
            },
        );
    });
    update_section(ui, t, update);
}

/// Managed-install update surface (rebuildup/hoxay#1606) — the GUI
/// half of the pc-setup staged-update contract: check the newest
/// stable tag, stage a release build in the background, apply it on
/// explicit "update & restart", or roll back. `apply`/`rollback`
/// legitimately quit this app — they only ever run from a click.
fn update_section(ui: &mut Ui<'_>, t: &Tokens, update: &crate::update::UpdateStore) {
    let snap = update.snapshot();
    section_heading(ui, t, "Updates", |_| {});
    section_card(ui, t, |ui, first| {
        if snap.install == crate::update::InstallKind::Dev {
            srow(
                ui,
                t,
                first,
                "Install",
                Some("This is a development build; in-app updates are unavailable."),
                |ui| {
                    status_badge(ui, t, "neutral", "dev");
                },
            );
            return;
        }
        if snap.install == crate::update::InstallKind::Standalone {
            srow(
                ui,
                t,
                first,
                "Install",
                Some("Standalone install — update checks run, but stage/apply need the hoxay lifecycle."),
                |ui| {
                    status_badge(ui, t, "neutral", "standalone");
                },
            );
        }
        let installed_label = if snap.status.installed_name.is_empty() {
            snap.current_version.clone()
        } else {
            format!("{} ({})", snap.status.installed_name, snap.current_version)
        };
        let installed_commit: String = snap.status.installed_commit.chars().take(8).collect();
        let installed_desc = if snap.state_dir.is_empty() {
            format!("Flavor: {}", snap.status.flavor)
        } else {
            format!(
                "Flavor: {} · {}",
                snap.status.flavor,
                if installed_commit.is_empty() {
                    snap.state_dir.clone()
                } else {
                    format!("commit {} · {}", installed_commit, snap.state_dir)
                }
            )
        };
        let installed_text = installed_label.clone();
        srow(ui, t, first, "Installed", Some(&installed_desc), |ui| {
            ui.text(installed_text)
                .text_size(12.0)
                .text_color(t.muted_foreground);
        });
        let (latest_status, latest_badge, latest_text, latest_desc) = match &snap.check {
            crate::update::CheckState::Checking => (
                "neutral",
                "checking".to_string(),
                "Checking…".to_string(),
                None,
            ),
            crate::update::CheckState::Error(e) => (
                "error",
                "error".to_string(),
                "Unavailable".to_string(),
                Some(e.clone()),
            ),
            _ => match &snap.latest {
                Some(tag) => {
                    let commit: String = tag.commit.chars().take(8).collect();
                    let source = if commit.is_empty() {
                        "Latest stable".to_string()
                    } else {
                        format!("Latest stable · commit {commit}")
                    };
                    if snap.update_available {
                        (
                            "warning",
                            "update".to_string(),
                            tag.name.clone(),
                            Some(match snap.asset {
                                crate::update::AssetAvailability::Unsupported => {
                                    format!("{source} — no build for this platform")
                                }
                                _ => source,
                            }),
                        )
                    } else {
                        (
                            "ok",
                            "current".to_string(),
                            tag.name.clone(),
                            Some(source),
                        )
                    }
                }
                None => (
                    "neutral",
                    "unknown".to_string(),
                    "Not checked yet".to_string(),
                    None,
                ),
            },
        };
        let latest_desc_ref = latest_desc.as_deref();
        srow(ui, t, first, "Latest stable", latest_desc_ref, |ui| {
            status_badge(ui, t, latest_status, &latest_badge);
            ui.text(latest_text)
                .text_size(12.0)
                .text_color(t.muted_foreground);
        });
        let staged_text = snap
            .status
            .pending
            .as_ref()
            .map(|p| format!("{} ({})", p.name, p.flavor))
            .unwrap_or_else(|| "None".to_string());
        let staged_desc = if snap.update_ready {
            Some("Staged and verified — apply restarts into it.".to_string())
        } else {
            None
        };
        let staged_desc_ref = staged_desc.as_deref();
        srow(ui, t, first, "Staged update", staged_desc_ref, |ui| {
            ui.text(staged_text)
                .text_size(12.0)
                .text_color(t.muted_foreground);
        });
        let busy = snap.action.is_some();
        let check_busy = matches!(snap.check, crate::update::CheckState::Checking);
        srow(
            ui,
            t,
            first,
            "Update",
            Some("Stage builds quietly in the background; only “Update & restart” quits and replaces this app."),
            |ui| {
                if ui
                    .button("Check")
                    .ghost()
                    .small()
                    .disabled(check_busy || busy)
                    .clicked()
                {
                    update.request_check();
                }
                if ui
                    .button("Prepare")
                    .ghost()
                    .small()
                    .disabled(
                        busy
                            || snap.asset == crate::update::AssetAvailability::Unsupported,
                    )
                    .clicked()
                {
                    update.request_stage();
                }
                if ui
                    .button("Update & restart")
                    .small()
                    .primary()
                    .disabled(!snap.update_ready || busy)
                    .clicked()
                {
                    update.request_apply();
                }
                if ui
                    .button("Roll back")
                    .ghost()
                    .small()
                    .disabled(snap.status.previous.is_empty() || busy)
                    .clicked()
                {
                    update.request_rollback();
                }
            },
        );
        // Progress + log — visible while a lifecycle script runs and
        // stays until the next action replaces the tail.
        if snap.action.is_some() || !snap.log_tail.is_empty() {
            if !*first {
                section_gap(ui, t);
            }
            *first = false;
            ui.column()
                .w_fill()
                .px(16.0)
                .py(12.0)
                .gap(4.0)
                .children(|ui| {
                    ui.row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .children(|ui| {
                            ui.text("Progress")
                                .text_sm()
                                .font_medium()
                                .text_color(t.foreground);
                            if let Some(kind) = snap.action {
                                let label = format!("{}…", kind.label());
                                status_badge(ui, t, "neutral", &label);
                            }
                        });
                    if let Some(path) = &snap.log_path {
                        ui.text(path.clone())
                            .text_size(11.0)
                            .text_color(t.muted_foreground);
                    }
                    if !snap.log_tail.is_empty() {
                        ui.text(snap.log_tail.clone())
                            .text_size(11.0)
                            .text_color(t.muted_foreground);
                    }
                });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_dialog_add_starts_empty() {
        let d = MachineDialog::add();
        assert_eq!(d.mode, MachineDialogMode::Add);
        assert!(d.machine.is_empty());
        assert!(d.error.is_none());
    }

    // Stop at the drawing boundary: registry mutations must never reach herdr.
    struct MachineDialogFixture {
        view: SettingsView,
        actions: Vec<DialogAction>,
    }

    impl cpui::App for MachineDialogFixture {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let action = self.view.draw_machine_dialog(ui);
            if action != DialogAction::None {
                self.actions.push(action);
                self.view.machine_dialog_open = false;
                ui.close_dialog(MACHINE_DIALOG_KEY);
            }
        }
    }

    fn machine_dialog_fixture(
        mode: MachineDialogMode,
    ) -> (cpui::Context, cpui::Offscreen, MachineDialogFixture) {
        let machine = MachineInfo {
            id: Some("fixture-id".into()),
            label: Some("Original".into()),
            ..MachineInfo::default()
        };
        let dialog = match mode {
            MachineDialogMode::Add => MachineDialog::add(),
            _ => MachineDialog::for_machine(mode, &machine),
        };
        let mut app = MachineDialogFixture {
            view: SettingsView {
                machine_dialog: Some(dialog),
                machine_dialog_open: true,
                ..SettingsView::default()
            },
            actions: Vec::new(),
        };
        let mut theme = crate::story_app::cpui_theme(true);
        theme.motion = 0.0;
        let mut context = cpui::Context::new(theme);
        let fonts = crate::tokens::product_fonts();
        let mut target = cpui::Offscreen::with_fonts(640.0, 480.0, 1.0, &fonts).unwrap();
        context.inject_input(|input| input.keys.push(Key::Enter));
        context.frame(&mut target, &mut app);
        context.frame(&mut target, &mut app);
        assert!(app.actions.is_empty(), "opening Enter must not confirm");
        if mode != MachineDialogMode::Remove {
            let tree = context.accessibility();
            let (_, node) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
            assert_eq!(node.role(), Role::TextInput);
            assert_eq!(node.label(), Some("Machine label"));
        }
        (context, target, app)
    }

    #[test]
    fn machine_dialog_rename_replaces_once_and_submits_trimmed_change() {
        let (mut context, mut target, mut app) = machine_dialog_fixture(MachineDialogMode::Rename);
        let dialog = app.view.machine_dialog.as_ref().unwrap();
        assert_eq!(dialog.label, "Original");
        assert_eq!(dialog.rename_update(), None);
        for (typed, expected) in [("  ", "  "), ("New", "  New"), (" name  ", "  New name  ")] {
            context.inject_input(|input| input.text.push_str(typed));
            context.frame(&mut target, &mut app);
            assert_eq!(app.view.machine_dialog.as_ref().unwrap().label, expected);
        }
        assert_eq!(
            app.view.machine_dialog.as_ref().unwrap().rename_update(),
            Some(("fixture-id", "New name"))
        );
        assert!(app.actions.is_empty());
        context.inject_input(|input| input.keys.push(Key::Enter));
        context.frame(&mut target, &mut app);
        context.frame(&mut target, &mut app);
        assert_eq!(app.actions, [DialogAction::Submit]);
    }

    #[test]
    fn machine_dialog_rename_skips_blank_and_unchanged_labels() {
        for label in ["   ", " Original "] {
            let (mut context, mut target, mut app) = machine_dialog_fixture(MachineDialogMode::Rename);
            context.inject_input(|input| input.text.push_str(label));
            context.frame(&mut target, &mut app);
            assert_eq!(app.view.machine_dialog.as_ref().unwrap().rename_update(), None);
        }
    }

    #[test]
    fn machine_dialog_rename_enter_on_cancel_does_not_submit() {
        let (mut context, mut target, mut app) = machine_dialog_fixture(MachineDialogMode::Rename);
        context.inject_input(|input| input.text.push_str("Changed"));
        context.frame(&mut target, &mut app);
        context.inject_input(|input| input.keys.push(Key::Tab));
        context.frame(&mut target, &mut app);
        context.frame(&mut target, &mut app);
        context.inject_input(|input| input.keys.push(Key::Enter));
        context.frame(&mut target, &mut app);
        assert_eq!(app.actions, [DialogAction::Cancel]);
    }

    #[test]
    fn machine_dialog_escape_cancels_and_add_label_enter_does_not_submit() {
        for mode in [
            MachineDialogMode::Rename,
            MachineDialogMode::Add,
            MachineDialogMode::Remove,
        ] {
            let (mut context, mut target, mut app) = machine_dialog_fixture(mode);
            if mode == MachineDialogMode::Add {
                context.inject_input(|input| input.keys.push(Key::Enter));
                context.frame(&mut target, &mut app);
                assert!(app.actions.is_empty());
            }
            context.inject_input(|input| input.keys.push(Key::Escape));
            context.frame(&mut target, &mut app);
            assert_eq!(app.actions, [DialogAction::Cancel]);
        }
    }

    #[test]
    fn integration_needs_install_matches_herdr_rule() {
        let info = |state: &str, available: bool| IntegrationInfo {
            target: "claude".into(),
            label: "Claude".into(),
            command: "claude".into(),
            available,
            state: state.into(),
        };
        assert!(integration_needs_install(&info("outdated", false)));
        assert!(integration_needs_install(&info("not_installed", true)));
        assert!(!integration_needs_install(&info("not_installed", false)));
        assert!(!integration_needs_install(&info("current", true)));
    }

    #[test]
    fn parse_integrations_reads_protocol_shape() {
        let result = Some(json!({
            "integrations": [{
                "target": "claude",
                "label": "Claude Code",
                "command": "claude",
                "available": true,
                "state": "current"
            }]
        }));
        let rows = parse_integrations(&result);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].target, "claude");
        assert_eq!(rows[0].state, "current");
        assert!(rows[0].available);
        assert!(parse_integrations(&None).is_empty());
    }

    #[test]
    fn storage_roundtrip_persists_then_restores_defaults() {
        let mut storage = LocalStorage::in_memory();

        // Empty store → every section falls back to defaults.
        assert_eq!(load_terminal(&storage), TERMINAL_DEFAULTS);
        assert_eq!(load_general(&storage), GENERAL_DEFAULTS);
        assert_eq!(
            load_notifications(&storage),
            NOTIFICATIONS_DEFAULTS
        );

        // Non-default writes re-load through `load_app_settings` —
        // the same path the per-frame shell reads use.
        let terminal = TerminalSettings {
            font_family: "JetBrains Mono".into(),
            font_size: 15.0,
            line_height: Some(1.3),
            scrollback_lines: 20_000,
            copy_on_select: true,
            copy_start_pattern: "^BEGIN".into(),
            copy_end_pattern: "END$".into(),
        };
        write_terminal(&mut storage, &terminal);
        write_general(
            &mut storage,
            &GeneralSettings {
                confirm_close_workspace: true,
            },
        );
        write_notifications(
            &mut storage,
            &NotificationsSettings {
                position: NotificationPosition::BottomLeft,
            },
        );
        let app = load_app_settings(&storage);
        assert_eq!(app.terminal, terminal);
        assert!(app.general.confirm_close_workspace);
        assert_eq!(
            app.notifications.position,
            NotificationPosition::BottomLeft
        );

        // `restoreDefaults` resets terminal + general + appearance and
        // leaves notifications untouched (TS parity).
        restore_defaults(&mut storage);
        let app = load_app_settings(&storage);
        assert_eq!(app.terminal, TERMINAL_DEFAULTS);
        assert_eq!(app.general, GENERAL_DEFAULTS);
        assert_eq!(
            app.notifications.position,
            NotificationPosition::BottomLeft
        );
        assert_eq!(
            storage.get_json(APPEARANCE_KEY),
            Some(json!(AppearanceMode::System.as_storage()))
        );
    }
}
