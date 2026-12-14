//! Lucide icon set for GPUI chrome (issue #861) — the `icon` field the
//! TS `PaletteAction`s carry as React nodes. Each variant maps to a
//! bundled `assets/icons/<name>.svg` generated from the pinned
//! `lucide-react` package (ISC license, see THIRD_PARTY_NOTICES).
//!
//! Rendering goes through the shared [`crate::agent_identity::AgentIconAssets`]
//! `AssetSource` (`icons/` prefix branch), so test hosts that skip the
//! asset source still lay out — `svg()` misses quietly like the agent
//! glyphs do.

use gpui::{px, AnyElement, IntoElement, SharedString, Styled};
use ui_kit::tokens::Palette;

/// One lucide glyph. Names match the `lucide-react` export used by the
/// TS source (`MonitorIcon` → [`UiIcon::Monitor`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiIcon {
    Monitor,
    Columns2,
    SquarePen,
    PanelLeft,
    PanelRight,
    Settings,
    SquareTerminal,
    SquarePlus,
    Maximize2,
    SquareSplitHorizontal,
    Rows2,
    SquareKanban,
    X,
    Pencil,
    Info,
    MessageSquare,
    Copy,
    FolderGit2,
    FolderKanban,
    SquarePlay,
    GitBranch,
    MessagesSquare,
    Gauge,
    Package,
    ArrowLeftRight,
    Bot,
    Sparkles,
    KeyRound,
    Layers,
    Server,
    Plug,
    ChevronLeft,
    ChevronRight,
    ChevronUp,
    ChevronDown,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Moon,
    Sun,
    Search,
    CalendarClock,
    History,
    RotateCcw,
    Settings2,
    Palette,
    Wrench,
    Terminal,
    Check,
    MousePointerClick,
    Minimize2,
    Wifi,
    Unplug,
    CheckCheck,
    MessageSquareText,
    Focus,
    Puzzle,
    ArrowUpRight,
    ArrowDownToLine,
    ArrowUpFromLine,
    ChevronsUpDown,
    CircleAlert,
    CircleCheck,
    CircleStop,
    CircleX,
    Database,
    Ellipsis,
    Eraser,
    Eye,
    FileTerminal,
    FolderOpen,
    FolderSearch,
    GitFork,
    GitPullRequest,
    Hourglass,
    LayoutGrid,
    Blocks,
    LoaderCircle,
    MapPin,
    Merge,
    PackagePlus,
    PanelLeftClose,
    Play,
    Plus,
    Minus,
    Power,
    RefreshCw,
    ScrollText,
    Send,
    SendHorizontal,
    ShieldCheck,
    SlidersHorizontal,
    Trash2,
    TriangleAlert,
    WifiOff,
}

impl UiIcon {
    /// Asset path inside `AgentIconAssets` (`icons/<kebab>.svg`).
    pub fn asset_path(self) -> &'static str {
        match self {
            UiIcon::Monitor => "icons/monitor.svg",
            UiIcon::Columns2 => "icons/columns-2.svg",
            UiIcon::SquarePen => "icons/square-pen.svg",
            UiIcon::PanelLeft => "icons/panel-left.svg",
            UiIcon::PanelRight => "icons/panel-right.svg",
            UiIcon::Settings => "icons/settings.svg",
            UiIcon::SquareTerminal => "icons/square-terminal.svg",
            UiIcon::SquarePlus => "icons/square-plus.svg",
            UiIcon::Maximize2 => "icons/maximize-2.svg",
            UiIcon::SquareSplitHorizontal => "icons/square-split-horizontal.svg",
            UiIcon::Rows2 => "icons/rows-2.svg",
            UiIcon::SquareKanban => "icons/square-kanban.svg",
            UiIcon::X => "icons/x.svg",
            UiIcon::Pencil => "icons/pencil.svg",
            UiIcon::Info => "icons/info.svg",
            UiIcon::MessageSquare => "icons/message-square.svg",
            UiIcon::Copy => "icons/copy.svg",
            UiIcon::FolderGit2 => "icons/folder-git-2.svg",
            UiIcon::FolderKanban => "icons/folder-kanban.svg",
            UiIcon::SquarePlay => "icons/square-play.svg",
            UiIcon::GitBranch => "icons/git-branch.svg",
            UiIcon::MessagesSquare => "icons/messages-square.svg",
            UiIcon::Gauge => "icons/gauge.svg",
            UiIcon::Package => "icons/package.svg",
            UiIcon::ArrowLeftRight => "icons/arrow-left-right.svg",
            UiIcon::Bot => "icons/bot.svg",
            UiIcon::Sparkles => "icons/sparkles.svg",
            UiIcon::KeyRound => "icons/key-round.svg",
            UiIcon::Layers => "icons/layers.svg",
            UiIcon::Server => "icons/server.svg",
            UiIcon::Plug => "icons/plug.svg",
            UiIcon::ChevronLeft => "icons/chevron-left.svg",
            UiIcon::ChevronRight => "icons/chevron-right.svg",
            UiIcon::ChevronUp => "icons/chevron-up.svg",
            UiIcon::ChevronDown => "icons/chevron-down.svg",
            UiIcon::ArrowLeft => "icons/arrow-left.svg",
            UiIcon::ArrowRight => "icons/arrow-right.svg",
            UiIcon::ArrowUp => "icons/arrow-up.svg",
            UiIcon::ArrowDown => "icons/arrow-down.svg",
            UiIcon::Moon => "icons/moon.svg",
            UiIcon::Sun => "icons/sun.svg",
            UiIcon::Search => "icons/search.svg",
            UiIcon::CalendarClock => "icons/calendar-clock.svg",
            UiIcon::History => "icons/history.svg",
            UiIcon::RotateCcw => "icons/rotate-ccw.svg",
            UiIcon::Settings2 => "icons/settings-2.svg",
            UiIcon::Palette => "icons/palette.svg",
            UiIcon::Wrench => "icons/wrench.svg",
            UiIcon::Terminal => "icons/terminal.svg",
            UiIcon::Check => "icons/check.svg",
            UiIcon::MousePointerClick => "icons/mouse-pointer-click.svg",
            UiIcon::Minimize2 => "icons/minimize-2.svg",
            UiIcon::Wifi => "icons/wifi.svg",
            UiIcon::Unplug => "icons/unplug.svg",
            UiIcon::CheckCheck => "icons/check-check.svg",
            UiIcon::MessageSquareText => "icons/message-square-text.svg",
            UiIcon::Focus => "icons/focus.svg",
            UiIcon::Puzzle => "icons/puzzle.svg",
            UiIcon::ArrowUpRight => "icons/arrow-up-right.svg",
            UiIcon::ArrowDownToLine => "icons/arrow-down-to-line.svg",
            UiIcon::ArrowUpFromLine => "icons/arrow-up-from-line.svg",
            UiIcon::ChevronsUpDown => "icons/chevrons-up-down.svg",
            UiIcon::CircleAlert => "icons/circle-alert.svg",
            UiIcon::CircleCheck => "icons/circle-check.svg",
            UiIcon::CircleStop => "icons/circle-stop.svg",
            UiIcon::CircleX => "icons/circle-x.svg",
            UiIcon::Database => "icons/database.svg",
            UiIcon::Ellipsis => "icons/ellipsis.svg",
            UiIcon::Eraser => "icons/eraser.svg",
            UiIcon::Eye => "icons/eye.svg",
            UiIcon::FileTerminal => "icons/file-terminal.svg",
            UiIcon::FolderOpen => "icons/folder-open.svg",
            UiIcon::FolderSearch => "icons/folder-search.svg",
            UiIcon::GitFork => "icons/git-fork.svg",
            UiIcon::GitPullRequest => "icons/git-pull-request.svg",
            UiIcon::Hourglass => "icons/hourglass.svg",
            UiIcon::LayoutGrid => "icons/layout-grid.svg",
            UiIcon::Blocks => "icons/blocks.svg",
            UiIcon::LoaderCircle => "icons/loader-circle.svg",
            UiIcon::MapPin => "icons/map-pin.svg",
            UiIcon::Merge => "icons/merge.svg",
            UiIcon::PackagePlus => "icons/package-plus.svg",
            UiIcon::PanelLeftClose => "icons/panel-left-close.svg",
            UiIcon::Play => "icons/play.svg",
            UiIcon::Plus => "icons/plus.svg",
            UiIcon::Minus => "icons/minus.svg",
            UiIcon::Power => "icons/power.svg",
            UiIcon::RefreshCw => "icons/refresh-cw.svg",
            UiIcon::ScrollText => "icons/scroll-text.svg",
            UiIcon::Send => "icons/send.svg",
            UiIcon::SendHorizontal => "icons/send-horizontal.svg",
            UiIcon::ShieldCheck => "icons/shield-check.svg",
            UiIcon::SlidersHorizontal => "icons/sliders-horizontal.svg",
            UiIcon::Trash2 => "icons/trash-2.svg",
            UiIcon::TriangleAlert => "icons/triangle-alert.svg",
            UiIcon::WifiOff => "icons/wifi-off.svg",
        }
    }

    /// `size-4` lucide glyph tinted `icon_muted` — the CommandItem icon
    /// color upstream (`text-icon-muted` on the search addon, inherited
    /// muted tone on rows).
    pub fn render(self, p: &Palette, size: f32) -> AnyElement {
        svg_icon(self, p.icon_muted, size)
    }
}

/// Bare `svg()` element for an icon at `size` px, tinted `color`.
pub fn svg_icon(icon: UiIcon, color: gpui::Hsla, size: f32) -> AnyElement {
    gpui::svg()
        .path(SharedString::from(icon.asset_path()))
        .size(px(size))
        .text_color(color)
        .into_any_element()
}

/// `AssetSource::load` branch for `icons/*.svg` — the literal
/// `include_bytes!` table keeps the bundle static.
pub(crate) fn ui_icon_svg(path: &str) -> Option<&'static [u8]> {
    let name = path.strip_prefix("icons/")?.strip_suffix(".svg")?;
    Some(match name {
        "monitor" => include_bytes!("../../assets/icons/nav/monitor.svg"),
        "columns-2" => include_bytes!("../../assets/icons/chrome/columns.svg"),
        "square-pen" => include_bytes!("../../assets/icons/square/pen.svg"),
        "panel-left" => include_bytes!("../../assets/icons/panel/left.svg"),
        "panel-right" => include_bytes!("../../assets/icons/panel/right.svg"),
        "settings" => include_bytes!("../../assets/icons/devices/settings.svg"),
        "square-terminal" => include_bytes!("../../assets/icons/square/terminal.svg"),
        "square-plus" => include_bytes!("../../assets/icons/square/plus.svg"),
        "maximize-2" => include_bytes!("../../assets/icons/chrome/maximize.svg"),
        "square-split-horizontal" => {
            include_bytes!("../../assets/icons/square/split-horizontal.svg")
        }
        "rows-2" => include_bytes!("../../assets/icons/chrome/rows.svg"),
        "square-kanban" => include_bytes!("../../assets/icons/square/kanban.svg"),
        "x" => include_bytes!("../../assets/icons/actions/x.svg"),
        "pencil" => include_bytes!("../../assets/icons/actions/pencil.svg"),
        "info" => include_bytes!("../../assets/icons/status/info.svg"),
        "message-square" => include_bytes!("../../assets/icons/message/square.svg"),
        "copy" => include_bytes!("../../assets/icons/actions/duplicate.svg"),
        "folder-git-2" => include_bytes!("../../assets/icons/folder/git-2.svg"),
        "folder-kanban" => include_bytes!("../../assets/icons/folder/kanban.svg"),
        "square-play" => include_bytes!("../../assets/icons/square/play.svg"),
        "git-branch" => include_bytes!("../../assets/icons/git/branch.svg"),
        "messages-square" => include_bytes!("../../assets/icons/data/messages-square.svg"),
        "gauge" => include_bytes!("../../assets/icons/status/gauge.svg"),
        "package" => include_bytes!("../../assets/icons/data/package.svg"),
        "arrow-left-right" => include_bytes!("../../assets/icons/arrow/left-right.svg"),
        "bot" => include_bytes!("../../assets/icons/devices/bot.svg"),
        "sparkles" => include_bytes!("../../assets/icons/theme/sparkles.svg"),
        "key-round" => include_bytes!("../../assets/icons/devices/key-round.svg"),
        "layers" => include_bytes!("../../assets/icons/data/layers.svg"),
        "server" => include_bytes!("../../assets/icons/devices/server.svg"),
        "plug" => include_bytes!("../../assets/icons/devices/plug.svg"),
        "chevron-left" => include_bytes!("../../assets/icons/chevron/left.svg"),
        "chevron-right" => include_bytes!("../../assets/icons/chevron/right.svg"),
        "chevron-up" => include_bytes!("../../assets/icons/chevron/up.svg"),
        "chevron-down" => include_bytes!("../../assets/icons/chevron/down.svg"),
        "arrow-left" => include_bytes!("../../assets/icons/arrow/left.svg"),
        "arrow-right" => include_bytes!("../../assets/icons/arrow/right.svg"),
        "arrow-up" => include_bytes!("../../assets/icons/arrow/up.svg"),
        "arrow-down" => include_bytes!("../../assets/icons/arrow/down.svg"),
        "moon" => include_bytes!("../../assets/icons/theme/moon.svg"),
        "sun" => include_bytes!("../../assets/icons/theme/sun.svg"),
        "search" => include_bytes!("../../assets/icons/data/search.svg"),
        "calendar-clock" => include_bytes!("../../assets/icons/data/calendar-clock.svg"),
        "history" => include_bytes!("../../assets/icons/status/history.svg"),
        "rotate-ccw" => include_bytes!("../../assets/icons/actions/rotate-ccw.svg"),
        "settings-2" => include_bytes!("../../assets/icons/chrome/settings.svg"),
        "palette" => include_bytes!("../../assets/icons/theme/palette.svg"),
        "wrench" => include_bytes!("../../assets/icons/transport/wrench.svg"),
        "terminal" => include_bytes!("../../assets/icons/devices/terminal.svg"),
        "check" => include_bytes!("../../assets/icons/actions/check.svg"),
        "mouse-pointer-click" => {
            include_bytes!("../../assets/icons/nav/mouse_pointer_click.svg")
        }
        "minimize-2" => include_bytes!("../../assets/icons/chrome/minimize.svg"),
        "wifi" => include_bytes!("../../assets/icons/status/wifi.svg"),
        "unplug" => include_bytes!("../../assets/icons/transport/unplug.svg"),
        "check-check" => include_bytes!("../../assets/icons/actions/check-check.svg"),
        "message-square-text" => {
            include_bytes!("../../assets/icons/message/square-text.svg")
        }
        "focus" => include_bytes!("../../assets/icons/nav/focus.svg"),
        "puzzle" => include_bytes!("../../assets/icons/devices/puzzle.svg"),
        "arrow-up-right" => include_bytes!("../../assets/icons/arrow/up-right.svg"),
        "arrow-down-to-line" => include_bytes!("../../assets/icons/arrow/down_to_line.svg"),
        "arrow-up-from-line" => include_bytes!("../../assets/icons/arrow/up_from_line.svg"),
        "chevrons-up-down" => include_bytes!("../../assets/icons/nav/chevrons_up_down.svg"),
        "circle-alert" => include_bytes!("../../assets/icons/circle/alert.svg"),
        "circle-check" => include_bytes!("../../assets/icons/circle/check.svg"),
        "circle-stop" => include_bytes!("../../assets/icons/circle/stop.svg"),
        "circle-x" => include_bytes!("../../assets/icons/circle/x.svg"),
        "database" => include_bytes!("../../assets/icons/data/database.svg"),
        "ellipsis" => include_bytes!("../../assets/icons/transport/ellipsis.svg"),
        "eraser" => include_bytes!("../../assets/icons/actions/eraser.svg"),
        "eye" => include_bytes!("../../assets/icons/status/eye.svg"),
        "file-terminal" => include_bytes!("../../assets/icons/devices/file-terminal.svg"),
        "folder-open" => include_bytes!("../../assets/icons/folder/open.svg"),
        "folder-search" => include_bytes!("../../assets/icons/folder/search.svg"),
        "git-fork" => include_bytes!("../../assets/icons/git/fork.svg"),
        "git-pull-request" => include_bytes!("../../assets/icons/git/pull-request.svg"),
        "hourglass" => include_bytes!("../../assets/icons/status/hourglass.svg"),
        "layout-grid" => include_bytes!("../../assets/icons/nav/layout-grid.svg"),
        "blocks" => include_bytes!("../../assets/icons/nav/blocks.svg"),
        "loader-circle" => include_bytes!("../../assets/icons/status/loader-circle.svg"),
        "map-pin" => include_bytes!("../../assets/icons/nav/map-pin.svg"),
        "merge" => include_bytes!("../../assets/icons/transport/merge.svg"),
        "package-plus" => include_bytes!("../../assets/icons/data/package-plus.svg"),
        "panel-left-close" => include_bytes!("../../assets/icons/panel/left-close.svg"),
        "play" => include_bytes!("../../assets/icons/transport/play.svg"),
        "plus" => include_bytes!("../../assets/icons/actions/plus.svg"),
        "minus" => include_bytes!("../../assets/icons/actions/minus.svg"),
        "power" => include_bytes!("../../assets/icons/transport/power.svg"),
        "refresh-cw" => include_bytes!("../../assets/icons/actions/refresh-cw.svg"),
        "scroll-text" => include_bytes!("../../assets/icons/data/scroll-text.svg"),
        "send" => include_bytes!("../../assets/icons/transport/send.svg"),
        "send-horizontal" => include_bytes!("../../assets/icons/horizontal/send.svg"),
        "shield-check" => include_bytes!("../../assets/icons/status/shield-check.svg"),
        "sliders-horizontal" => include_bytes!("../../assets/icons/horizontal/sliders.svg"),
        "trash-2" => include_bytes!("../../assets/icons/chrome/trash.svg"),
        "triangle-alert" => include_bytes!("../../assets/icons/status/triangle-alert.svg"),
        "wifi-off" => include_bytes!("../../assets/icons/status/wifi-off.svg"),
        _ => return None,
    })
}

/// Palette row id → lucide glyph, mirroring the `icon:` JSX each
/// `PaletteAction` carries in `CommandMenu.tsx`. `None` for ids with
/// no upstream counterpart (defensive — every emitted id maps).
pub fn for_palette_action(id: &str) -> Option<UiIcon> {
    use UiIcon::*;
    Some(match id {
        "new-workspace" => SquarePen,
        "toggle-sidebar" => PanelLeft,
        "settings" => Settings,
        "goto" => SquareTerminal,
        "keyboard-shortcuts" => KeyRound,
        "toggle-plugins-panel" => PanelRight,
        "panel-plugins" => Plug,
        "new-tab" => SquarePlus,
        "split-right" => Columns2,
        "toggle-zoom" => Maximize2,
        "split-down" => Rows2,
        "close-pane" | "close-tab" => X,
        "rename-tab" | "rename-pane" => Pencil,
        "pane-details" => Info,
        "pane-message" => MessageSquare,
        "pane-copy" => Copy,
        "panel-git" | "git-project-metadata" => FolderGit2,
        "panel-projects" => FolderKanban,
        "panel-scripts" => SquarePlay,
        "panel-worktrees" => GitBranch,
        "panel-conversations" => MessagesSquare,
        "panel-usage" => Gauge,
        "panel-artifacts" => Package,
        "panel-handoffs" => ArrowLeftRight,
        "panel-sessions" => Layers,
        "panel-controls" => Bot,
        "panel-textgen" => Sparkles,
        "panel-secrets" => KeyRound,
        "panel-machines" => Server,
        "panel-mcp" => Plug,
        "panel-checkpoints" => History,
        "panel-automations" => CalendarClock,
        "tab-move-left" => ChevronLeft,
        "tab-move-right" => ChevronRight,
        "workspace-move--1" => ChevronUp,
        "workspace-move-1" => ChevronDown,
        "theme-dark" => Moon,
        "theme-light" | "theme-system" => Sun,
        _ if id.starts_with("pane-swap-") => SquareSplitHorizontal,
        _ if id == "pane-focus-left" => ArrowLeft,
        _ if id == "pane-focus-right" => ArrowRight,
        _ if id == "pane-focus-up" => ArrowUp,
        _ if id == "pane-focus-down" => ArrowDown,
        _ if id.starts_with("ws-") || id.starts_with("mc-") => Monitor,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [UiIcon; 95] = [
        UiIcon::Monitor,
        UiIcon::Columns2,
        UiIcon::SquarePen,
        UiIcon::PanelLeft,
        UiIcon::PanelRight,
        UiIcon::Settings,
        UiIcon::SquareTerminal,
        UiIcon::SquarePlus,
        UiIcon::Maximize2,
        UiIcon::SquareSplitHorizontal,
        UiIcon::Rows2,
        UiIcon::SquareKanban,
        UiIcon::X,
        UiIcon::Pencil,
        UiIcon::Info,
        UiIcon::MessageSquare,
        UiIcon::Copy,
        UiIcon::FolderGit2,
        UiIcon::FolderKanban,
        UiIcon::SquarePlay,
        UiIcon::GitBranch,
        UiIcon::MessagesSquare,
        UiIcon::Gauge,
        UiIcon::Package,
        UiIcon::ArrowLeftRight,
        UiIcon::Bot,
        UiIcon::Sparkles,
        UiIcon::KeyRound,
        UiIcon::Layers,
        UiIcon::Server,
        UiIcon::Plug,
        UiIcon::ChevronLeft,
        UiIcon::ChevronRight,
        UiIcon::ChevronUp,
        UiIcon::ChevronDown,
        UiIcon::ArrowLeft,
        UiIcon::ArrowRight,
        UiIcon::ArrowUp,
        UiIcon::ArrowDown,
        UiIcon::Moon,
        UiIcon::Sun,
        UiIcon::Search,
        UiIcon::CalendarClock,
        UiIcon::History,
        UiIcon::RotateCcw,
        UiIcon::Settings2,
        UiIcon::Palette,
        UiIcon::Wrench,
        UiIcon::Terminal,
        UiIcon::Check,
        UiIcon::MousePointerClick,
        UiIcon::Minimize2,
        UiIcon::Wifi,
        UiIcon::Unplug,
        UiIcon::CheckCheck,
        UiIcon::MessageSquareText,
        UiIcon::Focus,
        UiIcon::Puzzle,
        UiIcon::ArrowUpRight,
        UiIcon::ArrowDownToLine,
        UiIcon::ArrowUpFromLine,
        UiIcon::ChevronsUpDown,
        UiIcon::CircleAlert,
        UiIcon::CircleCheck,
        UiIcon::CircleStop,
        UiIcon::CircleX,
        UiIcon::Database,
        UiIcon::Ellipsis,
        UiIcon::Eraser,
        UiIcon::Eye,
        UiIcon::FileTerminal,
        UiIcon::FolderOpen,
        UiIcon::FolderSearch,
        UiIcon::GitFork,
        UiIcon::GitPullRequest,
        UiIcon::Hourglass,
        UiIcon::LayoutGrid,
        UiIcon::LoaderCircle,
        UiIcon::MapPin,
        UiIcon::Merge,
        UiIcon::PackagePlus,
        UiIcon::PanelLeftClose,
        UiIcon::Play,
        UiIcon::Plus,
        UiIcon::Minus,
        UiIcon::Power,
        UiIcon::RefreshCw,
        UiIcon::ScrollText,
        UiIcon::Send,
        UiIcon::SendHorizontal,
        UiIcon::ShieldCheck,
        UiIcon::SlidersHorizontal,
        UiIcon::Trash2,
        UiIcon::TriangleAlert,
        UiIcon::WifiOff,
    ];

    #[test]
    fn every_ui_icon_resolves_a_bundled_svg() {
        for icon in ALL {
            let bytes = ui_icon_svg(icon.asset_path())
                .unwrap_or_else(|| panic!("{} did not resolve", icon.asset_path()));
            assert!(
                bytes.starts_with(b"<svg"),
                "{} is not an SVG document",
                icon.asset_path()
            );
            let text = String::from_utf8_lossy(bytes);
            assert!(
                text.contains("currentColor"),
                "{} does not use currentColor tinting",
                icon.asset_path()
            );
        }
    }

    #[test]
    fn every_bundled_icon_asset_is_resolvable() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons");
        for entry in std::fs::read_dir(dir).expect("assets/icons directory") {
            let entry = entry.expect("icon asset entry");
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.ends_with(".svg") {
                continue;
            }
            let path = format!("icons/{name}");
            assert!(
                ui_icon_svg(&path).is_some(),
                "{path} has no ui_icon_svg include arm"
            );
        }
    }
}
