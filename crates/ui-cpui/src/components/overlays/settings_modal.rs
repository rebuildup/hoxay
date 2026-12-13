//! CPUI port of `src/shell/overlays/SettingsModal.tsx` `SettingsModalFixture`
//! (issue #939 `settings.general` / `settings.terminal` /
//! `settings.launch-login`).
//!
//! The Web fixture mounts the pure `SettingsModalView` — section nav +
//! search, header (breadcrumb, restore-defaults, close) and the active
//! section page — over prop-driven `SettingsSectionState` slices. This
//! port renders the same composition: `DialogBackdrop` + a
//! `max-w-[72rem] max-h-[60rem]` rounded popup with the `w-60` sidebar
//! nav and the section page (`General`/`Appearance`/`Connections`/
//! `Terminal`/`Diagnostics`/`About`).
//!
//! Recorded approximations (same classes as sibling surface ports):
//! the Base UI `DialogPrimitive` chrome is hand-rendered (backdrop
//! alpha, centered panel, no focus trap/scroll-lock); `Select`
//! popups, `DropdownMenu` popups and `Tooltip` popups stay closed —
//! only triggers render; `SidebarInput` shows its placeholder (the
//! interactive input surrogate); lucide glyphs map onto `IconName`
//! (`Ellipsis`→`GripVertical`, `Settings2`→`Settings`); the mobile
//! header picker and titlebar drag strip are `sm:`/`max-sm:` gated
//! and skipped at the 1440px story viewport; `titlebarHeight` only
//! feeds CSS vars and is inert here.

use cpui::accesskit::Role;
use cpui::{FontWeight, IconName, Key, Place, Rect, Sizing, Ui};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};
use crate::tokens::{Tokens, RADIUS_XL};

use super::overlay::{surface, type_line_height};

const UI_BADGE: &str = "src/components/ui/feedback/status-badge.tsx";
const UI_BUTTON: &str = "src/components/ui/actions/button.tsx";
const UI_INPUT: &str = "src/components/ui/fields/input.tsx";
const UI_KBD: &str = "src/components/ui/fields/kbd.tsx";
const UI_MENU: &str = "src/components/ui/overlays/menu.tsx";
const UI_SELECT: &str = "src/components/ui/fields/select.tsx";
const UI_SIDEBAR: &str = "src/components/ui/layout/sidebar.tsx";
const UI_SWITCH: &str = "src/components/ui/actions/switch.tsx";
const THEME_TILES: &str = "src/components/ThemeModeTiles.tsx";
const MACHINE_DIALOG: &str = "src/components/dialogs/MachineDialog.tsx";
const SETTINGS_MODAL: &str = "src/shell/overlays/SettingsModal.tsx";

/* ------------------------------- props -------------------------------- */

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct FixtureProps {
    section: Option<String>,
    query: Option<String>,
    terminal: TerminalProps,
    general: GeneralProps,
    notifications: NotificationsProps,
    appearance: Option<String>,
    ghostty_active: bool,
    ghostty_theme_name: Option<String>,
    terminal_background: Option<TerminalBackgroundProps>,
    login_item: Option<LoginItemProps>,
    machines: Vec<MachineProps>,
    bridge_connection: Option<String>,
    health: Option<HealthProps>,
    health_error: Option<String>,
    ghostty_engine: Option<String>,
    config_reload: Option<ConfigReloadProps>,
    machine_dialog: Option<Value>,
    /// `integration.list` payload — `null`/absent renders the empty state
    /// (the Web fixture hardcodes loading/error/installing/busy).
    integrations: Option<Vec<IntegrationProps>>,
    integration_messages: Vec<String>,
}

/// `ConfigReloadState` (issue #1281) — `server.reload_config` probe
/// state for the Diagnostics row.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ConfigReloadProps {
    loading: bool,
    status: Option<String>,
    diagnostics: Vec<String>,
    error: Option<String>,
}

struct ConfigReloadState {
    loading: bool,
    status: Option<String>,
    diagnostics: Vec<String>,
    error: Option<String>,
}

/// Partial `TerminalSettings` — the fixture merges over
/// `TERMINAL_DEFAULTS`; `Option` fields keep that merge semantics.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct TerminalProps {
    font_family: Option<String>,
    font_size: Option<f64>,
    line_height: Option<f64>,
    scrollback_lines: Option<f64>,
    copy_on_select: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct GeneralProps {
    confirm_close_workspace: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct NotificationsProps {
    position: Option<String>,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(rename_all = "camelCase", default)]
struct BgImageProps {
    path: String,
    opacity: Option<f64>,
    position: Option<String>,
    fit: Option<String>,
    repeat: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct TerminalBackgroundProps {
    opacity: Option<f64>,
    image: Option<BgImageProps>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct LoginItemProps {
    supported: bool,
    open_at_login: bool,
}

/// `MachineInfo` — wire fields.
#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default)]
struct MachineProps {
    id: String,
    label: String,
    kind: String,
    target: Option<String>,
    session: Option<String>,
    enabled: bool,
    status: String,
    detail: Option<String>,
    version: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct HerdrHealthProps {
    reachable: bool,
    socket: String,
    version: Option<String>,
    protocol: Option<f64>,
    error: Option<String>,
}

/// `IntegrationInfo` — one agent integration target's install state
/// (issue #1284). Fields stay `String`/`bool` wire values; the section
/// view maps `state` onto badge/status text.
#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default)]
struct IntegrationProps {
    target: String,
    label: String,
    command: String,
    available: bool,
    state: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct HealthProps {
    version: String,
    commit: String,
    herdr: HerdrHealthProps,
}

/* --------------------------- resolved state ---------------------------- */

struct Settings {
    section: String,
    query: String,
    font_family: String,
    font_size: f64,
    line_height: Option<f64>,
    scrollback_lines: f64,
    copy_on_select: bool,
    confirm_close_workspace: bool,
    notif_position: String,
    appearance: String,
    ghostty_active: bool,
    ghostty_theme_name: Option<String>,
    bg_image: Option<BgImageProps>,
    bg_opacity: f64,
    login_item: Option<LoginItemProps>,
    machines: Vec<MachineProps>,
    bridge_connection: String,
    health: Option<HealthProps>,
    health_error: Option<String>,
    ghostty_engine: String,
    config_reload: ConfigReloadState,
    machine_dialog: Option<Value>,
    integrations: Option<Vec<IntegrationProps>>,
    integration_messages: Vec<String>,
    integration_machine: String,
    settings_changed: bool,
}

impl Settings {
    fn resolve(p: FixtureProps) -> Self {
        let t = &p.terminal;
        let appearance = p
            .appearance
            .clone()
            .unwrap_or_else(|| "system".to_string());
        let section = p
            .section
            .clone()
            .unwrap_or_else(|| "general".to_string());
        let section = if SECTIONS.iter().any(|(id, _, _)| *id == section) {
            section
        } else {
            "general".to_string()
        };
        // Web fixture: LOCAL_MACHINE ("local") when present, else the
        // first machine, else "local".
        let integration_machine = if p.machines.iter().any(|m| m.id == "local") {
            "local".to_string()
        } else {
            p.machines
                .first()
                .map(|m| m.id.clone())
                .unwrap_or_else(|| "local".to_string())
        };
        Self {
            settings_changed: settings_changed(&p),
            section,
            query: p.query.clone().unwrap_or_default(),
            font_family: t.font_family.clone().unwrap_or_default(),
            font_size: t.font_size.unwrap_or(13.0),
            line_height: t.line_height,
            scrollback_lines: t.scrollback_lines.unwrap_or(10_000.0),
            copy_on_select: t.copy_on_select.unwrap_or(false),
            confirm_close_workspace: p
                .general
                .confirm_close_workspace
                .unwrap_or(false),
            notif_position: p
                .notifications
                .position
                .clone()
                .unwrap_or_else(|| "top-right".to_string()),
            appearance,
            ghostty_active: p.ghostty_active,
            ghostty_theme_name: p.ghostty_theme_name,
            bg_image: p
                .terminal_background
                .as_ref()
                .and_then(|b| b.image.clone()),
            bg_opacity: p
                .terminal_background
                .as_ref()
                .and_then(|b| b.opacity)
                .unwrap_or(1.0),
            login_item: p.login_item,
            machines: p.machines,
            bridge_connection: p
                .bridge_connection
                .clone()
                .unwrap_or_else(|| "open".to_string()),
            health: p.health,
            health_error: p.health_error,
            ghostty_engine: p.ghostty_engine.unwrap_or_else(|| "idle".to_string()),
            config_reload: ConfigReloadState {
                loading: p.config_reload.as_ref().map(|c| c.loading).unwrap_or(false),
                status: p.config_reload.as_ref().and_then(|c| c.status.clone()),
                diagnostics: p
                    .config_reload
                    .as_ref()
                    .map(|c| c.diagnostics.clone())
                    .unwrap_or_default(),
                error: p.config_reload.as_ref().and_then(|c| c.error.clone()),
            },
            machine_dialog: p.machine_dialog,
            integrations: p.integrations,
            integration_messages: p.integration_messages,
            integration_machine,
        }
    }

    fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    fn needle(&self) -> String {
        self.query.trim().to_lowercase()
    }

    /// `visibleSections`/`settingResults` — the Web filter verbatim.
    fn nav_items(&self) -> (Vec<(&'static str, &'static str, IconName)>, Vec<usize>) {
        let needle = self.needle();
        if !self.searching() {
            return (SECTIONS.to_vec(), vec![]);
        }
        let sections: Vec<_> = SECTIONS
            .iter()
            .copied()
            .filter(|(_, label, _)| label.to_lowercase().contains(&needle))
            .collect();
        let results: Vec<usize> = SETTING_SEARCH
            .iter()
            .enumerate()
            .filter(|(_, (_, label, section, terms))| {
                label.to_lowercase().contains(&needle)
                    || terms.to_lowercase().contains(&needle)
                    || SECTIONS
                        .iter()
                        .any(|(id, l, _)| *id == *section && l.to_lowercase().contains(&needle))
            })
            .map(|(i, _)| i)
            .collect();
        (sections, results)
    }
}

const SECTIONS: [(&str, &str, IconName); 7] = [
    ("general", "General", IconName::Settings),
    ("appearance", "Appearance", IconName::Palette),
    ("connections", "Connections", IconName::Server),
    ("terminal", "Terminal", IconName::Terminal),
    ("diagnostics", "Diagnostics", IconName::Wrench),
    ("integrations", "Integrations", IconName::Modules),
    ("about", "About", IconName::Info),
];

const POSITION_LABELS: [(&str, &str); 6] = [
    ("top-left", "Top left"),
    ("top-center", "Top center"),
    ("top-right", "Top right"),
    ("bottom-left", "Bottom left"),
    ("bottom-center", "Bottom center"),
    ("bottom-right", "Bottom right"),
];

/// `SETTING_SEARCH` — `(anchor, label, section, terms)` verbatim.
const SETTING_SEARCH: [(&str, &str, &str, &str); 20] = [
    ("setting-launch-at-login", "Launch at login", "general", "startup boot open at login"),
    ("setting-confirm-close", "Confirm before closing workspace", "general", "close ask confirm panes"),
    ("setting-notification-position", "Notification position", "general", "toast notice corner position top right bottom left center"),
    ("setting-theme-mode", "Appearance", "appearance", "theme mode light dark system color scheme"),
    ("setting-ghostty-sync", "Ghostty theme sync", "appearance", "ghostty terminal colors palette sync"),
    ("setting-add-machine", "Add machine", "connections", "ssh remote endpoint add machine"),
    ("setting-font", "Font", "terminal", "family monospace typeface"),
    ("setting-font-size", "Font size", "terminal", "px size terminal"),
    ("setting-line-height", "Line height", "terminal", "spacing rows height"),
    ("setting-scrollback", "Scrollback lines", "terminal", "history buffer scroll"),
    ("setting-copy-on-select", "Copy on select", "terminal", "selection clipboard copy automatic"),
    ("setting-bridge", "Bridge", "diagnostics", "rpc connection websocket status"),
    ("setting-herdr", "Herdr", "diagnostics", "version protocol socket reachable"),
    ("setting-ghostty-engine", "Ghostty engine", "diagnostics", "wasm libghostty status"),
    ("setting-app-version", "App version", "diagnostics", "build version commit"),
    ("setting-motion-gate", "Motion visibility gate", "diagnostics", "animation spinner working motion visibility reduced report"),
    ("setting-integrations", "Integrations", "integrations", "agent cli install integrations pi claude codex"),
    ("setting-config-reload", "Reload herdr config", "diagnostics", "config reload server restart pick up changes"),
    ("setting-about-app", "hoxay", "about", "version about"),
    ("setting-license", "License", "about", "mit license notices"),
];

fn position_label(position: &str) -> &'static str {
    POSITION_LABELS
        .iter()
        .find(|(p, _)| *p == position)
        .map(|(_, l)| *l)
        .unwrap_or("Top right")
}

/// `settingsDifferFromDefaults` — persisted slices vs `*_DEFAULTS`.
fn settings_changed(p: &FixtureProps) -> bool {
    let t = &p.terminal;
    !t.font_family.as_deref().unwrap_or("").is_empty()
        || t.font_size.unwrap_or(13.0) != 13.0
        || t.line_height.is_some()
        || t.scrollback_lines.unwrap_or(10_000.0) != 10_000.0
        || t.copy_on_select.unwrap_or(false)
        || p.general.confirm_close_workspace.unwrap_or(false)
        || p.appearance.as_deref().unwrap_or("system") != "system"
}

/* ------------------------------ node helpers --------------------------- */

fn text_node(s: &str) -> Node {
    Node::Text {
        text: s.to_string(),
    }
}

fn component(path: &str, name: &str, props: Value, children: Vec<Node>) -> Node {
    Node::Component {
        component: format!("{path}#{name}"),
        props: Some(props),
        children,
    }
}

fn glyph_node(icon: &str, size: f64) -> Node {
    component(
        SETTINGS_MODAL,
        "SettingsGlyph",
        json!({ "icon": icon, "size": size }),
        vec![],
    )
}

fn button_node(
    size: &str,
    variant: &str,
    disabled: bool,
    aria_label: Option<&str>,
    children: Vec<Node>,
) -> Node {
    let mut props = json!({ "size": size, "variant": variant, "disabled": disabled });
    if let Some(l) = aria_label {
        props["aria-label"] = json!(l);
    }
    component(UI_BUTTON, "Button", props, children)
}

fn switch_node(checked: bool, disabled: bool, aria_label: &str) -> Node {
    component(
        UI_SWITCH,
        "Switch",
        json!({ "checked": checked, "disabled": disabled, "aria-label": aria_label }),
        vec![],
    )
}

fn input_node(value: &str, placeholder: Option<&str>, aria_label: &str, ty: Option<&str>) -> Node {
    let mut props = json!({ "value": value, "aria-label": aria_label });
    if let Some(p) = placeholder {
        props["placeholder"] = json!(p);
    }
    if let Some(t) = ty {
        props["type"] = json!(t);
    }
    component(UI_INPUT, "Input", props, vec![])
}

/// Closed `Select` — trigger + `SelectValue` display. The Web
/// `SelectTrigger` drops `aria-label` from the observed label (the
/// value text wins), so no `aria-label` is emitted here.
fn select_node(value: &str, display: &str, width: f64) -> Node {
    component(
        UI_SELECT,
        "Select",
        json!({ "value": value }),
        vec![component(
            UI_SELECT,
            "SelectTrigger",
            json!({ "fill": false, "width": width }),
            vec![component(
                UI_SELECT,
                "SelectValue",
                json!({}),
                vec![text_node(display)],
            )],
        )],
    )
}

fn badge_node(status: &str, label: &str) -> Node {
    component(
        UI_BADGE,
        "StatusBadge",
        json!({ "status": status, "size": "sm" }),
        vec![text_node(label)],
    )
}

/* ------------------------------ small helpers -------------------------- */

/// Styled text run — size/color/medium/mono/truncate knobs wrapped in
/// its Tailwind line box (cpui font metrics under-size the rungs).
fn styled_text(
    ui: &mut Ui<'_>,
    s: &str,
    size: f32,
    color: cpui::Color,
    weight: Option<FontWeight>,
    mono: bool,
    truncate: bool,
) {
    ui.column()
        .min_h(type_line_height(size))
        .justify_center()
        .children(|ui| {
            let mut el = ui.text(s.to_string()).text_size(size).text_color(color);
            if let Some(w) = weight {
                el = el.font_weight(w);
            }
            if mono {
                el = el.mono();
            }
            if truncate {
                el = el.truncate();
            }
            drop(el);
        });
}

/// `h3` row label — `styled_text` inside a fill-width `Role::Heading`
/// surface: the Web `h3` is `flex-1` inside its row, so the heading
/// node spans the label column, not just the glyph run.
fn heading_row_text(
    ui: &mut Ui<'_>,
    s: &str,
    size: f32,
    color: cpui::Color,
    weight: Option<FontWeight>,
    mono: bool,
    truncate: bool,
) {
    surface(ui, Role::Heading, s, true, false, |ui| {
        styled_text(ui, s, size, color, weight, mono, truncate);
    });
}

/// `h2` section title — `min-h-7` (28px) line box around the
/// semibold 16px run. `fill_w` mirrors whether the Web h2 sits in a
/// column flex (stretches, e.g. the standalone Theme section) or a
/// `justify-between` header row (shrink-wraps).
fn heading_title(ui: &mut Ui<'_>, title: &str, t: Tokens, fill_w: bool) {
    surface(ui, Role::Heading, title, fill_w, false, |ui| {
        ui.column().min_h(28.0).justify_center().children(|ui| {
            styled_text(ui, title, 16.0, t.foreground, Some(FontWeight::SEMIBOLD), false, false);
        });
    });
}

/// Painted lucide-class glyph — bumps `assets_icon` like the
/// registered glyph components (issue #939 asset axis).
fn paint_glyph(ui: &mut Ui<'_>, cx: &mut MountCx, name: IconName, size: f32, color: cpui::Color) {
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    // `[&_svg]:-mx-0.5` inside `ui.button` — same canvas
    // shrink as refresh_icon et al.
    let (iw, ih, idx) = super::overlay::icon_canvas_metrics(cx, size);
    ui.canvas(iw, ih).paint(move |p| {
        if suppressed {
            return;
        }
        p.icon(
            name,
            Rect::new(1.0 + idx, 1.0, size - 2.0, size - 2.0),
            color,
        );
    });
}

pub fn render_glyph(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let name = match props.get("icon").and_then(Value::as_str).unwrap_or("") {
        "search" => IconName::Search,
        "x" => IconName::Close,
        "settings-2" => IconName::Settings,
        "palette" => IconName::Palette,
        "server" => IconName::Server,
        "terminal" => IconName::Terminal,
        "wrench" => IconName::Wrench,
        "info" => IconName::Info,
        "plus" => IconName::Plus,
        "refresh-cw" => IconName::Refresh,
        "rotate-ccw" => IconName::RotateCcw,
        "ellipsis" => IconName::GripVertical,
        _ => IconName::Sparkle,
    };
    let size = props.get("size").and_then(Value::as_f64).unwrap_or(16.0) as f32;
    paint_glyph(ui, cx, name, size, cx.tokens.muted_foreground);
}

/// Semantic button surface for hand-rendered rows — full-size canvas
/// carries `Role::Button` + the DOM `textContent` label (evidence-
/// only; the fixture's actions are Web-local state).
fn row_button(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    label: &str,
    build: impl FnOnce(&mut Ui<'_>, &mut MountCx),
) {
    ui.stack().w_fill().children(|ui| {
        build(ui, cx);
        let canvas = ui
            .canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(Role::Button)
            .aria_label(label.to_string())
            .keys(&[Key::Space, Key::Enter])
            .paint(|_| {});
        if canvas.clicked()
            || ui.key_pressed_on(&canvas, Key::Space)
            || ui.key_pressed_on(&canvas, Key::Enter)
        {
            cx.events.push(format!("click:{label}"));
        }
    });
}

/// `*:not-first:border-t border-border/50` hairline between group
/// children.
fn group_hairline(ui: &mut Ui<'_>, t: Tokens) {
    ui.column().w_fill().h(1.0).bg(t.border.alpha(0.5));
}

/// `SettingsRow` — `flex items-center justify-between gap-4 px-3 py-3
/// sm:px-4`: label+description column, controls row.
fn settings_row(
    ui: &mut Ui<'_>,
    label: &str,
    description: Option<&str>,
    cx: &mut MountCx,
    controls: impl FnOnce(&mut Ui<'_>, &mut MountCx),
) {
    let t = cx.tokens;
    ui.row()
        .w_fill()
        .items_center()
        .gap(16.0)
        .px(16.0)
        .py(12.0)
        .children(|ui| {
            ui.column().w(Sizing::FILL).min_w(0.0).gap(4.0).children(|ui| {
                heading_row_text(ui, label, 14.0, t.foreground, Some(FontWeight::MEDIUM), false, false);
                if let Some(d) = description {
                    styled_text(ui, d, 12.0, t.muted_foreground, None, false, false);
                }
            });
            ui.row()
                .items_center()
                .gap(8.0)
                .children(|ui| controls(ui, cx));
        });
}

/// `SettingsSection` — `flex flex-col gap-2.5`: title header row +
/// `rounded-xl border border-border/60 bg-card/40` group; `body`
/// renders the rows and inserts `group_hairline` between them.
fn settings_section(
    ui: &mut Ui<'_>,
    title: &str,
    t: Tokens,
    cx: &mut MountCx,
    header_action: Option<impl FnOnce(&mut Ui<'_>, &mut MountCx)>,
    body: impl FnOnce(&mut Ui<'_>, &mut MountCx),
) {
    ui.column().w_fill().gap(10.0).children(|ui| {
        ui.row()
            .w_fill()
            .min_h(28.0)
            .items_center()
            .justify_between()
            .gap(16.0)
            .px(16.0)
            .children(|ui| {
                heading_title(ui, title, t, false);
                if let Some(action) = header_action {
                    ui.row()
                        .min_h(28.0)
                        .min_w(28.0)
                        .items_center()
                        .justify_end()
                        .children(|ui| action(ui, cx));
                }
            });
        ui.column()
            .w_fill()
            .rounded(RADIUS_XL)
            .border(1.0, t.border.alpha(0.6))
            .bg(t.card.alpha(0.4))
            .shadow(2.0, 1.0, cpui::Color::hex(0x000000).alpha(0.05))
            .children(|ui| body(ui, cx));
    });
}

/// `p.text-xs.text-muted-foreground` note inside a settings group
/// (the Machines section intro / empty state).
fn group_note(ui: &mut Ui<'_>, text: &str, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.row().w_fill().px(16.0).pt(12.0).pb(8.0).children(|ui| {
        styled_text(ui, text, 12.0, t.muted_foreground, None, false, false);
    });
}

/* ---------------------------- section views ---------------------------- */

fn section_general(ui: &mut Ui<'_>, s: &Settings, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().gap(32.0).children(|ui| {
        settings_section(ui, "Application", t, cx, None::<fn(&mut Ui<'_>, &mut MountCx)>, |ui, cx| {
            let t = cx.tokens;
            let login_desc = match &s.login_item {
                None => "Available in the desktop app.",
                Some(l) if l.supported => "Start hoxay when you sign in.",
                Some(_) => "Not supported on this platform.",
            };
            settings_row(ui, "Launch at login", Some(login_desc), cx, |ui, cx| {
                render_node(
                    ui,
                    &switch_node(
                        s.login_item.as_ref().map(|l| l.open_at_login).unwrap_or(false),
                        s.login_item.is_none() || !s.login_item.as_ref().map(|l| l.supported).unwrap_or(false),
                        "Launch at login",
                    ),
                    cx,
                    false,
                );
            });
            group_hairline(ui, t);
            settings_row(
                ui,
                "Confirm before closing workspace",
                Some("Ask before closing a workspace that still has panes."),
                cx,
                |ui, cx| {
                    render_node(
                        ui,
                        &switch_node(s.confirm_close_workspace, false, "Confirm before closing workspace"),
                        cx,
                        false,
                    );
                },
            );
        });
        settings_section(ui, "Notifications", t, cx, None::<fn(&mut Ui<'_>, &mut MountCx)>, |ui, cx| {
            settings_row(
                ui,
                "Notification position",
                Some("Where in-app notices stack. Top positions stay clear of the window titlebar."),
                cx,
                |ui, cx| {
                    render_node(
                        ui,
                        &select_node(
                            &s.notif_position.clone(),
                            position_label(&s.notif_position),
                            144.0,
                        ),
                        cx,
                        false,
                    );
                },
            );
        });
    });
}

fn section_appearance(ui: &mut Ui<'_>, s: &Settings, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().gap(32.0).children(|ui| {
        // Theme — standalone section, tiles not inside the group card.
        ui.column().w_fill().gap(10.0).children(|ui| {
            ui.row()
                .w_fill()
                .min_h(28.0)
                .items_center()
                .gap(8.0)
                .px(16.0)
                .children(|ui| {
                    heading_title(ui, "Theme", t, true);
                });
            render_node(
                ui,
                &component(
                    THEME_TILES,
                    "ThemeModeTiles",
                    json!({ "mode": s.appearance }),
                    vec![],
                ),
                cx,
                false,
            );
        });
        settings_section(ui, "Terminal", t, cx, None::<fn(&mut Ui<'_>, &mut MountCx)>, |ui, cx| {
            let t = cx.tokens;
            let desc = if s.appearance == "ghostty" {
                if s.ghostty_active {
                    format!(
                        "Interface and terminal colors follow your Ghostty theme{}.",
                        s.ghostty_theme_name
                            .as_ref()
                            .map(|n| format!(" ({n})"))
                            .unwrap_or_default()
                    )
                } else {
                    "Ghostty sync selected, but no Ghostty palette is available — the default theme is used.".to_string()
                }
            } else {
                "Interface and terminal colors follow your Ghostty configuration.".to_string()
            };
            settings_row(ui, "Ghostty theme sync", Some(&desc), cx, |ui, cx| {
                render_node(
                    ui,
                    &switch_node(s.appearance == "ghostty", false, "Ghostty theme sync"),
                    cx,
                    false,
                );
            });
            if let Some(img) = &s.bg_image {
                let mut parts: Vec<String> = Vec::new();
                parts.push(img.fit.clone().unwrap_or_else(|| "contain".to_string()));
                if let Some(pos) = &img.position {
                    if pos != "center" {
                        parts.push(pos.clone());
                    }
                }
                if img.repeat.unwrap_or(false) {
                    parts.push("repeat".to_string());
                }
                if let Some(o) = img.opacity {
                    if o != 1.0 {
                        parts.push(format!("opacity {o}"));
                    }
                }
                if s.bg_opacity != 1.0 {
                    parts.push(format!("background opacity {}", s.bg_opacity));
                }
                let desc = if parts.is_empty() {
                    img.path.clone()
                } else {
                    format!("{} — {}", img.path, parts.join(", "))
                };
                group_hairline(ui, t);
                settings_row(ui, "Terminal background image", Some(&desc), cx, |_, _| {});
            }
        });
    });
}

/// `machineConnectAction` — label + action or `None`.
fn machine_connect_action(m: &MachineProps) -> Option<(&'static str, &'static str)> {
    if m.kind == "local" {
        return None;
    }
    if m.status == "online" || m.status == "connecting" || m.status == "reconnecting" {
        return Some(("Disconnect", "disconnect"));
    }
    if !m.enabled {
        return None;
    }
    let reconnect = m.status != "offline";
    Some((if reconnect { "Reconnect" } else { "Connect" }, "connect"))
}

fn machine_status_badge(status: &str) -> &'static str {
    match status {
        "online" => "ok",
        "offline" | "unreachable" | "error" => "error",
        _ => "warning",
    }
}

fn machine_row(ui: &mut Ui<'_>, m: &MachineProps, cx: &mut MountCx) {
    let t = cx.tokens;
    let desc = m.detail.clone().unwrap_or_else(|| {
        if m.kind == "local" {
            "This machine".to_string()
        } else {
            let joined = [m.target.clone(), m.session.clone()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
            if joined.is_empty() {
                "SSH endpoint".to_string()
            } else {
                joined
            }
        }
    });
    let badge_text = format!(
        "{}{}",
        m.status,
        m.version
            .as_ref()
            .map(|v| format!(" · herdr {v}"))
            .unwrap_or_default()
    );
    settings_row(ui, &m.label.clone(), Some(&desc), cx, |ui, cx| {
        render_node(ui, &badge_node(machine_status_badge(&m.status), &badge_text), cx, false);
        if let Some((label, _)) = machine_connect_action(m) {
            render_node(
                ui,
                &button_node("sm", "outline", false, None, vec![text_node(label)]),
                cx,
                false,
            );
        }
        if m.kind == "ssh" {
            // `DropdownMenu` > trigger(`Button icon-sm ghost` aria
            // "Actions for {label}") > Ellipsis — popup stays closed.
            render_node(
                ui,
                &component(
                    UI_MENU,
                    "DropdownMenu",
                    json!({}),
                    vec![component(
                        UI_MENU,
                        "DropdownMenuTrigger",
                        json!({}),
                        vec![button_node(
                            "icon-sm",
                            "ghost",
                            false,
                            Some(&format!("Actions for {}", m.label)),
                            vec![glyph_node("ellipsis", 16.0)],
                        )],
                    )],
                ),
                cx,
                false,
            );
        }
        let _ = t;
    });
}

fn section_connections(ui: &mut Ui<'_>, s: &Settings, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().gap(32.0).children(|ui| {
        settings_section(
            ui,
            "Machines",
            t,
            cx,
            Some(|ui: &mut Ui<'_>, cx: &mut MountCx| {
                render_node(
                    ui,
                    &button_node(
                        "xs",
                        "ghost-muted",
                        false,
                        None,
                        vec![glyph_node("plus", 12.0), text_node("Add machine")],
                    ),
                    cx,
                    false,
                );
            }),
            |ui, cx| {
                let t = cx.tokens;
                group_note(ui, "SSH endpoints and the local session hoxay can attach to.", cx);
                // `*:not-first:border-t` — every group child after the
                // intro note carries the hairline, empty state included.
                group_hairline(ui, t);
                if s.machines.is_empty() {
                    ui.row().w_fill().px(16.0).pb(12.0).children(|ui| {
                        styled_text(
                            ui,
                            "No machines configured yet.",
                            12.0,
                            t.muted_foreground,
                            None,
                            false,
                            false,
                        );
                    });
                    return;
                }
                for (i, m) in s.machines.iter().enumerate() {
                    if i > 0 {
                        group_hairline(ui, t);
                    }
                    machine_row(ui, m, cx);
                }
            },
        );
        if let Some(dialog) = &s.machine_dialog {
            render_node(
                ui,
                &component(
                    MACHINE_DIALOG,
                    "MachineDialog",
                    json!({ "state": dialog, "onClose": null }),
                    vec![],
                ),
                cx,
                false,
            );
        }
    });
}

fn section_terminal(ui: &mut Ui<'_>, s: &Settings, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().gap(32.0).children(|ui| {
        settings_section(ui, "Terminal", t, cx, None::<fn(&mut Ui<'_>, &mut MountCx)>, |ui, cx| {
            settings_row(
                ui,
                "Font",
                Some("Terminal font family; empty uses the app monospace stack."),
                cx,
                |ui, cx| {
                    ui.column().w(224.0).children(|ui| {
                        render_node(
                            ui,
                            &input_node(
                                &s.font_family.clone(),
                                Some("SF Mono, Menlo, monospace"),
                                "Terminal font family",
                                None,
                            ),
                            cx,
                            false,
                        );
                    });
                },
            );
            group_hairline(ui, cx.tokens);
            settings_row(ui, "Font size", Some("Base terminal size in pixels."), cx, |ui, cx| {
                ui.column().w(96.0).children(|ui| {
                    render_node(
                        ui,
                        &input_node(
                            &format!("{}", s.font_size),
                            None,
                            "Terminal font size",
                            Some("number"),
                        ),
                        cx,
                        false,
                    );
                });
            });
            group_hairline(ui, cx.tokens);
            let lh_value = s
                .line_height
                .map(|v| format!("{v}"))
                .unwrap_or_else(|| "auto".to_string());
            let lh_display = s
                .line_height
                .map(|v| format!("{v}×"))
                .unwrap_or_else(|| "Auto".to_string());
            settings_row(
                ui,
                "Line height",
                Some("Cell height as a multiple of the font size."),
                cx,
                |ui, cx| {
                    render_node(
                        ui,
                        &select_node(&lh_value, &lh_display, 128.0),
                        cx,
                        false,
                    );
                },
            );
            group_hairline(ui, cx.tokens);
            settings_row(
                ui,
                "Scrollback lines",
                Some("Lines of history kept per pane; applies to open panes immediately."),
                cx,
                |ui, cx| {
                    ui.column().w(96.0).children(|ui| {
                        render_node(
                            ui,
                            &input_node(
                                &format!("{}", s.scrollback_lines as i64),
                                None,
                                "Terminal scrollback lines",
                                Some("number"),
                            ),
                            cx,
                            false,
                        );
                    });
                },
            );
            group_hairline(ui, cx.tokens);
            settings_row(
                ui,
                "Copy on select",
                Some("Copy a finished text selection to the clipboard automatically. Applies to open panes immediately."),
                cx,
                |ui, cx| {
                    render_node(
                        ui,
                        &switch_node(s.copy_on_select, false, "Copy on select"),
                        cx,
                        false,
                    );
                },
            );
        });
    });
}

fn section_diagnostics(ui: &mut Ui<'_>, s: &Settings, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().gap(32.0).children(|ui| {
        settings_section(
            ui,
            "Diagnostics",
            t,
            cx,
            Some(|ui: &mut Ui<'_>, cx: &mut MountCx| {
                render_node(
                    ui,
                    &button_node(
                        "sm",
                        "ghost",
                        false,
                        None,
                        vec![glyph_node("refresh-cw", 14.0), text_node("Refresh")],
                    ),
                    cx,
                    false,
                );
            }),
            |ui, cx| {
                // Bridge.
                let (bridge_status, bridge_text) = match s.bridge_connection.as_str() {
                    "open" => ("ok", "Connected"),
                    "connecting" => ("warning", "Connecting"),
                    _ => ("error", "Disconnected"),
                };
                settings_row(ui, "Bridge", Some("herdr RPC connection state."), cx, |ui, cx| {
                    render_node(ui, &badge_node(bridge_status, bridge_text), cx, false);
                });
                group_hairline(ui, cx.tokens);
                // Herdr.
                let herdr_desc = match &s.health {
                    Some(h) if h.herdr.reachable => format!("Reachable at {}", h.herdr.socket),
                    Some(h) => format!(
                        "Unreachable{}",
                        h.herdr
                            .error
                            .as_ref()
                            .map(|e| format!(" — {e}"))
                            .unwrap_or_default()
                    ),
                    None => s
                        .health_error
                        .clone()
                        .unwrap_or_else(|| "Checking…".to_string()),
                };
                let (herdr_status, herdr_text) = match &s.health {
                    Some(h) if h.herdr.reachable => (
                        "ok",
                        format!(
                            "v{} · protocol {}",
                            h.herdr.version.clone().unwrap_or_else(|| "?".to_string()),
                            h.herdr
                                .protocol
                                .map(|p| format!("{p}"))
                                .unwrap_or_else(|| "?".to_string())
                        ),
                    ),
                    Some(_) => ("error", "Unreachable".to_string()),
                    None => (
                        "neutral",
                        if s.health_error.is_some() {
                            "Error".to_string()
                        } else {
                            "Checking…".to_string()
                        },
                    ),
                };
                settings_row(ui, "Herdr", Some(&herdr_desc), cx, |ui, cx| {
                    render_node(ui, &badge_node(herdr_status, &herdr_text), cx, false);
                });
                group_hairline(ui, cx.tokens);
                // Ghostty engine.
                let (engine_status, engine_text) = match s.ghostty_engine.as_str() {
                    "ready" => ("ok", "Ready"),
                    "error" => ("error", "Error"),
                    "loading" => ("neutral", "Loading…"),
                    _ => ("neutral", "Not loaded"),
                };
                settings_row(
                    ui,
                    "Ghostty engine",
                    Some("libghostty-vt WASM terminal core."),
                    cx,
                    |ui, cx| {
                        render_node(ui, &badge_node(engine_status, engine_text), cx, false);
                    },
                );
                group_hairline(ui, cx.tokens);
                // App version.
                let version_text = match (&s.health, &s.health_error) {
                    (Some(h), _) => format!(
                        "{} ({})",
                        h.version,
                        h.commit.chars().take(8).collect::<String>()
                    ),
                    (None, Some(_)) => "Unavailable".to_string(),
                    (None, None) => "…".to_string(),
                };
                settings_row(ui, "App version", Some("Build identity for support."), cx, |ui, cx| {
                    let t = cx.tokens;
                    ui.row().items_center().children(|ui| {
                        styled_text(ui, &version_text, 12.0, t.muted_foreground, None, true, false);
                    });
                });
                group_hairline(ui, cx.tokens);
                // Motion visibility gate.
                settings_row(
                    ui,
                    "Motion visibility gate",
                    Some("Captures the inputs that gate Working/connect spinners (issue #420): reduced-motion, document visibility, observer state and computed animation values. Paste the report into the issue when animations look frozen."),
                    cx,
                    |ui, cx| {
                        render_node(
                            ui,
                            &button_node("sm", "ghost", false, None, vec![text_node("Copy report")]),
                            cx,
                            false,
                        );
                    },
                );
                group_hairline(ui, cx.tokens);
                // Reload herdr config (issue #1281) — badge mirrors the
                // last `server.reload_config` report; diagnostics render
                // under the row like the TS fixture.
                let (reload_status, reload_text) = if s.config_reload.loading {
                    ("neutral", "Reloading…".to_string())
                } else if s.config_reload.error.is_some()
                    || s.config_reload.status.as_deref() == Some("failed")
                {
                    ("error", "Error".to_string())
                } else {
                    match s.config_reload.status.as_deref() {
                        Some("applied") => ("ok", "applied".to_string()),
                        Some("partial") => ("warning", "partial".to_string()),
                        Some(_) => ("error", s.config_reload.status.clone().unwrap_or_default()),
                        None => ("neutral", "Idle".to_string()),
                    }
                };
                settings_row(
                    ui,
                    "Reload herdr config",
                    Some("Re-read herdr server configuration from disk and apply it live."),
                    cx,
                    |ui, cx| {
                        ui.row().items_center().gap(8.0).children(|ui| {
                            render_node(
                                ui,
                                &badge_node(reload_status, &reload_text),
                                cx,
                                false,
                            );
                            render_node(
                                ui,
                                &button_node(
                                    "sm",
                                    "ghost",
                                    s.config_reload.loading,
                                    None,
                                    vec![text_node("Reload")],
                                ),
                                cx,
                                false,
                            );
                        });
                    },
                );
                if s.config_reload.error.is_some()
                    || !s.config_reload.diagnostics.is_empty()
                {
                    group_hairline(ui, cx.tokens);
                    let t = cx.tokens;
                    ui.column()
                        .px(16.0)
                        .py(10.0)
                        .gap(4.0)
                        .children(|ui| {
                            if let Some(error) = &s.config_reload.error {
                                styled_text(ui, error, 12.0, t.destructive, None, false, false);
                            }
                            for line in s.config_reload.diagnostics.iter().take(6) {
                                styled_text(ui, line, 12.0, t.muted_foreground, None, false, false);
                            }
                        });
                }
            },
        );
    });
}

/// `integrationNeedsInstall` — herdr `integration_needs_install`:
/// outdated, or available-but-not-installed (issue #1284).
fn integration_needs_install(info: &IntegrationProps) -> bool {
    info.state == "outdated" || (info.available && info.state == "not_installed")
}

/// `integrationStatus` — badge status + label per `IntegrationState`.
fn integration_status(info: &IntegrationProps) -> (&'static str, String) {
    match info.state.as_str() {
        "current" => ("ok", "Installed".to_string()),
        "outdated" => ("warning", "Update available".to_string()),
        "not_installed" if info.available => ("info", "Available".to_string()),
        _ => ("neutral", "Not found".to_string()),
    }
}

/// One integration row — `SettingsRow` with status badge and the
/// install/update or uninstall action (hoxay adds per-row uninstall;
/// upstream exposes it CLI-only).
fn integration_row(ui: &mut Ui<'_>, info: &IntegrationProps, cx: &mut MountCx) {
    let (badge_status, badge_label) = integration_status(info);
    let description = format!(
        "{} · {}",
        info.command,
        if info.available {
            "agent CLI detected"
        } else {
            "agent CLI not found on this host"
        }
    );
    settings_row(ui, &info.label, Some(&description), cx, |ui, cx| {
        render_node(ui, &badge_node(badge_status, &badge_label), cx, false);
        if integration_needs_install(info) {
            let label = if info.state == "outdated" { "Update" } else { "Install" };
            render_node(
                ui,
                &button_node("sm", "secondary", false, None, vec![text_node(label)]),
                cx,
                false,
            );
        } else if info.state == "current" {
            render_node(
                ui,
                &button_node("sm", "ghost", false, None, vec![text_node("Uninstall")]),
                cx,
                false,
            );
        }
    });
}

/// Integrations section (issue #1284) — herdr Settings ▸ Integrations:
/// per-target install state plus a batch install of everything needing
/// it. Fixture props mirror the Web fixture: `integrations` list,
/// `integrationMessages`, machine selector state resolved in
/// `Settings::resolve`; loading/error/installing/busy stay at the
/// fixture defaults.
fn section_integrations(ui: &mut Ui<'_>, s: &Settings, cx: &mut MountCx) {
    let t = cx.tokens;
    let list = s.integrations.as_deref().unwrap_or(&[]);
    let needs_install = list.iter().filter(|i| integration_needs_install(i)).count();
    ui.column().w_fill().gap(32.0).children(|ui| {
        settings_section(
            ui,
            "Agent integrations",
            t,
            cx,
            Some(|ui: &mut Ui<'_>, cx: &mut MountCx| {
                ui.row().items_center().gap(8.0).children(|ui| {
                    if s.machines.len() > 1 {
                        let display = s
                            .machines
                            .iter()
                            .find(|m| m.id == s.integration_machine)
                            .map(|m| m.label.clone())
                            .unwrap_or_else(|| s.integration_machine.clone());
                        render_node(
                            ui,
                            &select_node(&s.integration_machine, &display, 144.0),
                            cx,
                            false,
                        );
                    }
                    render_node(
                        ui,
                        &button_node(
                            "sm",
                            "ghost",
                            false,
                            None,
                            vec![glyph_node("refresh-cw", 14.0), text_node("Refresh")],
                        ),
                        cx,
                        false,
                    );
                    render_node(
                        ui,
                        &button_node(
                            "sm",
                            "default",
                            needs_install == 0,
                            None,
                            vec![text_node("Install recommended")],
                        ),
                        cx,
                        false,
                    );
                });
            }),
            |ui, cx| {
                let t = cx.tokens;
                if list.is_empty() {
                    ui.row().w_fill().px(16.0).py(12.0).children(|ui| {
                        styled_text(
                            ui,
                            "No integration targets available",
                            14.0,
                            t.muted_foreground,
                            None,
                            false,
                            false,
                        );
                    });
                    return;
                }
                for (i, info) in list.iter().enumerate() {
                    if i > 0 {
                        group_hairline(ui, t);
                    }
                    integration_row(ui, info, cx);
                }
            },
        );
        if !s.integration_messages.is_empty() {
            settings_section(ui, "Results", t, cx, None::<fn(&mut Ui<'_>, &mut MountCx)>, |ui, cx| {
                let t = cx.tokens;
                for message in s.integration_messages.iter().take(6) {
                    ui.row().w_fill().px(16.0).py(4.0).children(|ui| {
                        styled_text(ui, message, 12.0, t.muted_foreground, None, false, false);
                    });
                }
            });
        }
    });
}

fn section_about(ui: &mut Ui<'_>, s: &Settings, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().gap(32.0).children(|ui| {
        settings_section(ui, "About", t, cx, None::<fn(&mut Ui<'_>, &mut MountCx)>, |ui, cx| {
            let version_text = s
                .health
                .as_ref()
                .map(|h| {
                    format!(
                        "{} ({})",
                        h.version,
                        h.commit.chars().take(8).collect::<String>()
                    )
                })
                .unwrap_or_else(|| "…".to_string());
            settings_row(ui, "hoxay", Some("A personal GUI client for herdr."), cx, |ui, cx| {
                let t = cx.tokens;
                ui.row().items_center().children(|ui| {
                    styled_text(ui, &version_text, 12.0, t.muted_foreground, None, true, false);
                });
            });
            group_hairline(ui, cx.tokens);
            settings_row(
                ui,
                "Design system",
                Some("UI primitives and tokens from T3 Code (MIT)."),
                cx,
                |ui, cx| {
                    let t = cx.tokens;
                    ui.row().items_center().children(|ui| {
                        styled_text(ui, "T3 Code", 14.0, t.muted_foreground, None, false, false);
                    });
                },
            );
            group_hairline(ui, cx.tokens);
            settings_row(
                ui,
                "Terminal engine",
                Some("libghostty-vt compiled to WASM (MIT)."),
                cx,
                |ui, cx| {
                    let t = cx.tokens;
                    ui.row().items_center().children(|ui| {
                        styled_text(ui, "Ghostty", 14.0, t.muted_foreground, None, false, false);
                    });
                },
            );
            group_hairline(ui, cx.tokens);
            settings_row(
                ui,
                "License",
                Some("hoxay is MIT licensed; third-party notices in THIRD_PARTY_NOTICES.md."),
                cx,
                |ui, cx| {
                    let t = cx.tokens;
                    ui.row().items_center().children(|ui| {
                        styled_text(ui, "MIT", 14.0, t.muted_foreground, None, false, false);
                    });
                },
            );
        });
    });
}

/* ------------------------------ modal chrome --------------------------- */

/// `<nav>` accessible label — the Web observer derives it from the
/// nav's textContent: the Kbd "/" (only while not searching), the
/// visible section labels, then the "Settings" group + result rows.
fn nav_label(s: &Settings) -> String {
    let (visible, results) = s.nav_items();
    let mut label = String::new();
    if !s.searching() {
        label.push('/');
    }
    for (_, l, _) in &visible {
        label.push_str(l);
    }
    if s.searching() && visible.is_empty() && results.is_empty() {
        label.push_str("No settings found");
    }
    if !results.is_empty() {
        label.push_str("Settings");
        for &i in &results {
            let (_, rl, section, _) = SETTING_SEARCH[i];
            label.push_str(rl);
            if let Some((_, sl, _)) = SECTIONS.iter().find(|(id, _, _)| *id == section) {
                label.push_str(sl);
            }
        }
    }
    label
}

/// Section nav — `w-60 shrink-0 border-r bg-sidebar` with the search
/// row, section buttons and search-result rows.
fn render_nav(ui: &mut Ui<'_>, s: &Settings, cx: &mut MountCx) {
    let t = cx.tokens;
    let searching = s.searching();
    let (visible, results) = s.nav_items();
    let nav_label = nav_label(s);

    surface(ui, Role::Navigation, &nav_label, false, true, |ui| {
    ui.column()
        .w(240.0)
        .h_fill()
        .gap(4.0)
        .bg(t.sidebar_global)
        .px(8.0)
        .pt(8.0)
        .pb(12.0)
        .children(|ui| {
            // Search row — `h-8 gap-2 rounded-md px-2 py-1.5`.
            ui.row()
                .w_fill()
                .h(32.0)
                .items_center()
                .gap(8.0)
                .rounded(RADIUS_XL / 1.5)
                .px(8.0)
                .py(6.0)
                .children(|ui| {
                    paint_glyph(ui, cx, IconName::Search, 16.0, t.sidebar_global_muted_foreground);
                    render_node(
                        ui,
                        &component(
                            UI_SIDEBAR,
                            "SidebarInput",
                            json!({ "placeholder": "Search", "aria-label": "Search settings" }),
                            vec![],
                        ),
                        cx,
                        false,
                    );
                    if searching {
                        render_node(
                            ui,
                            &button_node(
                                "icon-micro",
                                "ghost-muted",
                                false,
                                Some("Clear settings search"),
                                vec![glyph_node("x", 12.0)],
                            ),
                            cx,
                            false,
                        );
                    } else {
                        render_node(
                            ui,
                            &component(UI_KBD, "Kbd", json!({}), vec![text_node("/")]),
                            cx,
                            false,
                        );
                    }
                });
            if searching && visible.is_empty() && results.is_empty() {
                ui.row().w_fill().justify_center().px(8.0).py(24.0).children(|ui| {
                    styled_text(
                        ui,
                        "No settings found",
                        12.0,
                        t.sidebar_global_muted_foreground,
                        None,
                        false,
                        false,
                    );
                });
            }
            // `mt-1` — no margin API; `pt` shifts the list identically.
            ui.column().w_fill().pt(4.0).gap(4.0).children(|ui| {
                for (id, label, icon) in &visible {
                    let is_active = *id == s.section;
                    nav_button(ui, cx, label, *icon, is_active, id);
                }
                if !results.is_empty() {
                    ui.row().w_fill().px(8.0).pt(8.0).pb(2.0).children(|ui| {
                        styled_text(
                            ui,
                            "Settings",
                            11.0,
                            t.sidebar_global_muted_foreground.alpha(0.7),
                            Some(FontWeight::MEDIUM),
                            false,
                            false,
                        );
                    });
                    for &i in &results {
                        let (_, label, section, _) = SETTING_SEARCH[i];
                        let section_label = SECTIONS
                            .iter()
                            .find(|(id, _, _)| *id == section)
                            .map(|(_, l, _)| *l)
                            .unwrap_or("");
                        search_result_button(ui, cx, label, section_label);
                    }
                }
            });
        });
    });
}

/// Section nav `<button>` — `h-8 gap-2 ps-2.5 pe-2 text-sm`, active
/// `bg-sidebar-row-selected font-medium`.
fn nav_button(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    label: &str,
    icon: IconName,
    active: bool,
    _section: &str,
) {
    let t = cx.tokens;
    row_button(ui, cx, label, |ui, cx| {
        let mut row = ui
            .row()
            .w_fill()
            .h(32.0)
            .items_center()
            .gap(8.0)
            .pl(10.0)
            .pr(8.0)
            .rounded(8.0);
        if active {
            row = row.bg(t.sidebar_global_row_selected);
        }
        row.children(|ui| {
            paint_glyph(
                ui,
                cx,
                icon,
                16.0,
                if active {
                    t.sidebar_global_foreground
                } else {
                    t.sidebar_global_muted_foreground.alpha(0.8)
                },
            );
            let color = if active {
                t.sidebar_global_foreground
            } else {
                t.sidebar_global_muted_foreground.alpha(0.8)
            };
            styled_text(ui, label, 14.0, color, active.then_some(FontWeight::MEDIUM), false, true);
        });
    });
}

/// Search-result `<button>` — same chrome, `Settings2` glyph + label
/// + right-aligned section label.
fn search_result_button(ui: &mut Ui<'_>, cx: &mut MountCx, label: &str, section_label: &str) {
    let t = cx.tokens;
    let acc = format!("{label}{section_label}");
    row_button(ui, cx, &acc, |ui, cx| {
        ui.row()
            .w_fill()
            .h(32.0)
            .items_center()
            .gap(8.0)
            .pl(10.0)
            .pr(8.0)
            .rounded(8.0)
            .children(|ui| {
                paint_glyph(ui, cx, IconName::Settings, 16.0, t.sidebar_global_muted_foreground.alpha(0.8));
                ui.row().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(
                        ui,
                        label,
                        14.0,
                        t.sidebar_global_muted_foreground.alpha(0.8),
                        None,
                        false,
                        true,
                    );
                });
                styled_text(
                    ui,
                    section_label,
                    12.0,
                    t.sidebar_global_muted_foreground.alpha(0.7),
                    None,
                    false,
                    false,
                );
            });
    });
}

/// Header — `h-12 border-b` breadcrumb (`Settings / {label}`) +
/// restore-defaults + close actions.
fn render_header(ui: &mut Ui<'_>, s: &Settings, cx: &mut MountCx) {
    let t = cx.tokens;
    // The `sm:hidden` mobile picker (`ArrowLeftIcon` back button)
    // stays in the Web DOM at 0×0 — counted by `collectAssets` but
    // invisible here; bump the icon bucket without painting.
    cx.assets_icon += 1;
    let active_label = SECTIONS
        .iter()
        .find(|(id, _, _)| *id == s.section)
        .map(|(_, l, _)| *l)
        .unwrap_or("General");
    ui.row()
        .w_fill()
        .h(48.0)
        .items_center()
        .gap(12.0)
        .pl(20.0)
        .pr(8.0)
        .children(|ui| {
            // Breadcrumb `nav > ol > li` — navigation + list/listitem
            // roles; the "/" separator `li` is aria-hidden on the Web
            // leg but still observed.
            surface(ui, Role::Navigation, "Settings breadcrumb", false, false, |ui| {
                let list_label = format!("Settings/{active_label}");
                surface(ui, Role::List, &list_label, false, false, |ui| {
                    ui.row().items_center().gap(12.0).children(|ui| {
                        for (item, color, weight) in [
                            ("Settings", t.muted_foreground, Some(FontWeight::MEDIUM)),
                            ("/", t.icon_muted, None),
                            (active_label, t.foreground, Some(FontWeight::MEDIUM)),
                        ] {
                            surface(ui, Role::ListItem, item, false, false, |ui| {
                                styled_text(ui, item, 14.0, color, weight, false, true);
                            });
                        }
                    });
                });
            });
            ui.row().w_fill().justify_end().items_center().gap(4.0).children(|ui| {
                render_node(
                    ui,
                    &button_node(
                        "xs",
                        "ghost",
                        !s.settings_changed,
                        None,
                        vec![glyph_node("rotate-ccw", 14.0), text_node("Restore app defaults")],
                    ),
                    cx,
                    false,
                );
                render_node(
                    ui,
                    &button_node("icon-sm", "ghost", false, Some("Close"), vec![glyph_node("x", 16.0)]),
                    cx,
                    false,
                );
            });
        });
    // `border-b border-border` — 1px rule below the 48px header row.
    ui.column().w_fill().h(1.0).bg(t.border);
}

/// Section page dispatch — `max-w-4xl mx-auto px-5 sm:px-6 pt-6 pb-12`.
fn render_section(ui: &mut Ui<'_>, s: &Settings, cx: &mut MountCx) {
    match s.section.as_str() {
        "appearance" => section_appearance(ui, s, cx),
        "connections" => section_connections(ui, s, cx),
        "terminal" => section_terminal(ui, s, cx),
        "diagnostics" => section_diagnostics(ui, s, cx),
        "integrations" => section_integrations(ui, s, cx),
        "about" => section_about(ui, s, cx),
        _ => section_general(ui, s, cx),
    }
}

/// `SettingsModalFixture` — `DialogBackdrop` + popup (`max-w-[72rem]
/// max-h-[60rem] rounded-2xl border`) > nav + (header + section page).
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let parsed: FixtureProps =
        serde_json::from_value(props.clone()).unwrap_or_default();
    let s = Settings::resolve(parsed);
    let t = cx.tokens;

    // `DialogBackdrop` — `background` 60% (dark 64%). The stack
    // wrapper is the proven overlay pattern (dialog.rs/command.rs):
    // backdrop column + centered viewport column as stacked layers.
    ui.overlay(Place::Fill).children(|ui| {
        ui.stack().w_fill().h_fill().children(|ui| {
            let alpha = if cx.dark { 0.64 } else { 0.60 };
            ui.column().w_fill().h_fill().bg(t.background.alpha(alpha));
            // Viewport — `sm:p-6 lg:p-10` → 40px at the 1440px viewport.
            ui.column()
                .w_fill()
                .h_fill()
                .items_center()
                .justify_center()
                .p(40.0)
                .children(|ui| {
                    // `fill_h` stack → the popup row's `h_fill` resolves
                    // against the padded viewport (900 − 2×40 = 820).
                    surface(ui, Role::Dialog, "Settings", false, true, |ui| {
                    ui.row()
                        .w(1152.0)
                        .max_w(1152.0)
                        .h_fill()
                        .rounded(16.0)
                        .border(1.0, t.border)
                        .bg(t.background)
                        .overflow_hidden()
                        .children(|ui| {
                            render_nav(ui, &s, cx);
                            // `border-r border-border` — 1px rule between
                            // the nav rail and the content column.
                            ui.column().w(1.0).h_fill().bg(t.border);
                            ui.column()
                                .w(Sizing::FILL)
                                .min_w(0.0)
                                .h_fill()
                                .children(|ui| {
                                    render_header(ui, &s, cx);
                                    ui.column()
                                        .w_fill()
                                        .h_fill()
                                        .children(|ui| {
                                            ui.column()
                                                .w_fill()
                                                .h_fill()
                                                .items_center()
                                                .children(|ui| {
                                                    ui.column()
                                                        .w(896.0)
                                                        .max_w(896.0)
                                                        .w_fill()
                                                        .flex_col()
                                                        .gap(32.0)
                                                        .px(24.0)
                                                        .pt(24.0)
                                                        .pb(48.0)
                                                        .children(|ui| {
                                                            render_section(ui, &s, cx);
                                                        });
                                                });
                                        });
                                });
                        });
                    });
                });
            });
        });
}
