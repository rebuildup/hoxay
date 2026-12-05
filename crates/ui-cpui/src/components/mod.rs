//! CPUI implementations of the product components the shared story
//! manifests reference (issue #913). Each entry maps the same
//! `path#Export` ref the Web runner resolves in `src/` to the CPUI port;
//! `a11y_role` is the primary AccessKit role the component emits, used
//! by fault injection (`drop-first-role-node`).

use cpui::Ui;
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::MountCx;

pub type ComponentFn = fn(&mut Ui<'_>, &Value, &[Node], &mut MountCx);

pub struct ComponentDef {
    pub render: ComponentFn,
    pub a11y_role: Option<&'static str>,
    /// Whether the component paints an icon/glyph asset (Asset axis).
    pub has_icon: bool,
}

/// Look up the CPUI port for a manifest component ref
/// (`src/path.tsx#Export`). Returns `None` for refs with no port yet —
/// the mount renders a visible marker so missing ports fail loudly.
pub fn lookup(component_ref: &str) -> Option<ComponentDef> {
    let (path, name) = component_ref.split_once('#')?;
    let def = match (path, name) {
        ("src/components/ui/button.tsx", "Button") => ComponentDef {
            render: button::render,
            a11y_role: Some("button"),
            has_icon: false,
        },
        ("src/components/ui/alert.tsx", "Alert") => ComponentDef {
            render: alert::render_alert,
            a11y_role: Some("alert"),
            has_icon: false,
        },
        ("src/components/ui/alert.tsx", "AlertTitle")
        | ("src/components/ui/alert.tsx", "AlertDescription")
        | ("src/components/ui/alert.tsx", "AlertAction") => ComponentDef {
            render: alert::render_slot,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/input.tsx", "Input") => ComponentDef {
            render: input::render,
            a11y_role: Some("textbox"),
            has_icon: false,
        },
        // The Web `Textarea` maps to the input port (`rows`/resize are
        // recorded diffs — same convention as `dialogs.rs`); its
        // accessible name falls back to `textContent` (the value),
        // unlike `<input>`'s `placeholder` fallback.
        ("src/components/ui/input.tsx", "Textarea") => ComponentDef {
            render: input::render_textarea,
            a11y_role: Some("textbox"),
            has_icon: false,
        },
        ("src/components/ui/spinner.tsx", "Spinner") => ComponentDef {
            render: spinner::render,
            a11y_role: Some("status"),
            has_icon: true,
        },
        ("src/components/surfaceLayout.tsx", "SurfaceLoadingRows") => ComponentDef {
            render: surface::render_loading_rows,
            a11y_role: Some("status"),
            has_icon: false,
        },
        ("src/components/surfaceLayout.tsx", "SurfaceSkeletonRows") => ComponentDef {
            render: surface::render_skeleton_rows,
            a11y_role: Some("status"),
            has_icon: false,
        },
        // issue #937 — remaining surfaceLayout variants.
        ("src/components/surfaceLayout.tsx", "SurfacePanelHeader") => ComponentDef {
            render: surface::render_panel_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/surfaceLayout.tsx", "SurfaceSection") => ComponentDef {
            render: surface::render_section,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/surfaceLayout.tsx", "SurfaceDetailsSection") => ComponentDef {
            render: surface::render_details_section,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/surfaceLayout.tsx", "SurfaceGroupHeader") => ComponentDef {
            render: surface::render_group_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/surfaceLayout.tsx", "SurfaceGroup") => ComponentDef {
            render: surface::render_group,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/surfaceLayout.tsx", "SurfaceRow") => ComponentDef {
            render: surface::render_row,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/surfaceLayout.tsx", "SurfaceLoadingRow") => ComponentDef {
            render: surface::render_loading_row,
            a11y_role: Some("status"),
            has_icon: false,
        },
        ("src/components/surfaceLayout.tsx", "SurfaceNote") => ComponentDef {
            render: surface::render_note,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/surfaceLayout.tsx", "SurfaceEmpty") => ComponentDef {
            render: surface::render_surface_empty,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/surfaceLayout.tsx", "MutationFeedback") => ComponentDef {
            render: surface::render_mutation_feedback,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ThemeModeTiles.tsx", "ThemeModeTiles")
        | ("src/components/ThemeModeTiles.tsx", "ThemeModeTilesFixture") => ComponentDef {
            render: theme_tiles::render_tiles,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/agentIcons.tsx", "AgentProviderIcon") => ComponentDef {
            render: agent_status::render_provider_icon,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/ui/badge.tsx", "Badge") => ComponentDef {
            render: badge::render,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/status-badge.tsx", "StatusBadge") => ComponentDef {
            render: badge::render_status,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/kbd.tsx", "Kbd") => ComponentDef {
            render: kbd::render,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/kbd.tsx", "KbdGroup") => ComponentDef {
            render: kbd::render_group,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/separator.tsx", "Separator") => ComponentDef {
            render: separator::render,
            a11y_role: Some("separator"),
            has_icon: false,
        },
        ("src/components/ui/skeleton.tsx", "Skeleton") => ComponentDef {
            render: skeleton::render,
            a11y_role: None,
            has_icon: false,
        },
        // issue #931 — overlay/form primitives.
        ("src/components/ui/dialog.tsx", "Dialog")
        | ("src/components/ui/dialog.tsx", "DialogPortal")
        | ("src/components/ui/dialog.tsx", "DialogViewport")
        | ("src/components/ui/dialog.tsx", "DialogTrigger")
        | ("src/components/ui/dialog.tsx", "DialogClose") => ComponentDef {
            render: dialog::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/dialog.tsx", "DialogPopup")
        | ("src/components/ui/dialog.tsx", "DialogContent") => ComponentDef {
            render: dialog::render_popup,
            a11y_role: Some("dialog"),
            has_icon: true, // close glyph
        },
        ("src/components/ui/dialog.tsx", "DialogHeader") => ComponentDef {
            render: dialog::render_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/dialog.tsx", "DialogFooter") => ComponentDef {
            render: dialog::render_footer,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/dialog.tsx", "DialogTitle") => ComponentDef {
            render: dialog::render_title,
            a11y_role: Some("heading"),
            has_icon: false,
        },
        ("src/components/ui/dialog.tsx", "DialogDescription") => ComponentDef {
            render: dialog::render_description,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/dialog.tsx", "DialogPanel") => ComponentDef {
            render: dialog::render_panel,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/dialog.tsx", "DialogAction") => ComponentDef {
            render: dialog::render_action,
            a11y_role: Some("button"),
            has_icon: false,
        },
        ("src/components/ui/popover.tsx", "Popover")
        | ("src/components/ui/popover.tsx", "PopoverTrigger")
        | ("src/components/ui/popover.tsx", "PopoverClose") => ComponentDef {
            render: popover::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/popover.tsx", "PopoverPopup")
        | ("src/components/ui/popover.tsx", "PopoverContent") => ComponentDef {
            render: popover::render_popup,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/popover.tsx", "PopoverTitle") => ComponentDef {
            render: popover::render_title,
            a11y_role: Some("heading"),
            has_icon: false,
        },
        ("src/components/ui/tooltip.tsx", "Tooltip")
        | ("src/components/ui/tooltip.tsx", "TooltipTrigger")
        | ("src/components/ui/tooltip.tsx", "TooltipScrollDismissArea") => ComponentDef {
            render: tooltip::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/tooltip.tsx", "TooltipPopup") => ComponentDef {
            render: tooltip::render_popup,
            a11y_role: Some("tooltip"),
            has_icon: false,
        },
        ("src/components/ui/sheet.tsx", "Sheet")
        | ("src/components/ui/sheet.tsx", "SheetPortal")
        | ("src/components/ui/sheet.tsx", "SheetBackdrop")
        | ("src/components/ui/sheet.tsx", "SheetOverlay")
        | ("src/components/ui/sheet.tsx", "SheetViewport") => ComponentDef {
            render: sheet::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/sheet.tsx", "SheetPopup")
        | ("src/components/ui/sheet.tsx", "SheetContent") => ComponentDef {
            render: sheet::render_popup,
            a11y_role: Some("dialog"),
            has_icon: true, // close glyph
        },
        ("src/components/ui/sheet.tsx", "SheetHeader") => ComponentDef {
            render: sheet::render_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/sheet.tsx", "SheetTitle") => ComponentDef {
            render: sheet::render_title,
            a11y_role: Some("heading"),
            has_icon: false,
        },
        ("src/components/ui/sheet.tsx", "SheetDescription") => ComponentDef {
            render: sheet::render_description,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/menu.tsx", "Menu")
        | ("src/components/ui/menu.tsx", "DropdownMenu")
        | ("src/components/ui/menu.tsx", "MenuTrigger")
        | ("src/components/ui/menu.tsx", "DropdownMenuTrigger")
        | ("src/components/ui/menu.tsx", "DropdownMenuGroup")
        | ("src/components/ui/menu.tsx", "MenuSub")
        | ("src/components/ui/menu.tsx", "DropdownMenuSub")
        | ("src/components/ui/menu.tsx", "MenuSearchInput") => ComponentDef {
            render: menu::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/menu.tsx", "MenuGroup") => ComponentDef {
            render: menu::render_group,
            a11y_role: Some("group"),
            has_icon: false,
        },
        ("src/components/ui/menu.tsx", "MenuPopup")
        | ("src/components/ui/menu.tsx", "DropdownMenuContent") => ComponentDef {
            render: menu::render_popup,
            a11y_role: Some("menu"),
            has_icon: false,
        },
        ("src/components/ui/menu.tsx", "MenuSubPopup")
        | ("src/components/ui/menu.tsx", "DropdownMenuSubContent") => ComponentDef {
            render: menu::render_sub_popup,
            a11y_role: Some("menu"),
            has_icon: false,
        },
        ("src/components/ui/menu.tsx", "MenuItem")
        | ("src/components/ui/menu.tsx", "DropdownMenuItem") => ComponentDef {
            render: menu::render_item,
            a11y_role: Some("menuitem"),
            has_icon: false,
        },
        ("src/components/ui/menu.tsx", "MenuItemLabel") => ComponentDef {
            render: menu::render_item_label,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/menu.tsx", "MenuSubTrigger")
        | ("src/components/ui/menu.tsx", "DropdownMenuSubTrigger") => ComponentDef {
            render: menu::render_sub_trigger,
            a11y_role: Some("menuitem"),
            has_icon: true, // chevron glyph
        },
        ("src/components/ui/menu.tsx", "MenuCheckboxItem")
        | ("src/components/ui/menu.tsx", "DropdownMenuCheckboxItem") => ComponentDef {
            render: menu::render_checkbox_item,
            a11y_role: Some("menuitemcheckbox"),
            has_icon: false,
        },
        ("src/components/ui/menu.tsx", "MenuRadioGroup") => ComponentDef {
            render: menu::render_radio_group,
            a11y_role: Some("group"),
            has_icon: false,
        },
        ("src/components/ui/menu.tsx", "DropdownMenuRadioGroup") => ComponentDef {
            render: menu::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/menu.tsx", "MenuRadioItem")
        | ("src/components/ui/menu.tsx", "DropdownMenuRadioItem") => ComponentDef {
            render: menu::render_radio_item,
            a11y_role: Some("menuitemradio"),
            has_icon: false,
        },
        ("src/components/ui/menu.tsx", "MenuRadioItemIndicator") => ComponentDef {
            render: menu::render_radio_indicator,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/ui/menu.tsx", "MenuGroupLabel")
        | ("src/components/ui/menu.tsx", "DropdownMenuLabel") => ComponentDef {
            render: menu::render_group_label,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/menu.tsx", "MenuSeparator")
        | ("src/components/ui/menu.tsx", "DropdownMenuSeparator") => ComponentDef {
            render: menu::render_separator,
            a11y_role: Some("separator"),
            has_icon: false,
        },
        ("src/components/ui/menu.tsx", "MenuShortcut")
        | ("src/components/ui/menu.tsx", "DropdownMenuShortcut") => ComponentDef {
            render: menu::render_shortcut,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/menu.tsx", "MenuItemDetail") => ComponentDef {
            render: menu::render_item_detail,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/context-menu.tsx", "ContextMenu")
        | ("src/components/ui/context-menu.tsx", "ContextMenuSub") => ComponentDef {
            render: menu::render_context_root,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/context-menu.tsx", "ContextMenuTrigger") => ComponentDef {
            render: menu::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/context-menu.tsx", "ContextMenuContent")
        | ("src/components/ui/context-menu.tsx", "ContextMenuSubPopup") => ComponentDef {
            render: menu::render_context_content,
            a11y_role: Some("menu"),
            has_icon: false,
        },
        ("src/components/ui/context-menu.tsx", "ContextMenuItem") => ComponentDef {
            render: menu::render_context_item,
            a11y_role: Some("menuitem"),
            has_icon: false,
        },
        ("src/components/ui/context-menu.tsx", "ContextMenuSeparator") => ComponentDef {
            render: menu::render_context_separator,
            a11y_role: Some("separator"),
            has_icon: false,
        },
        ("src/components/ui/context-menu.tsx", "ContextMenuSubTrigger") => ComponentDef {
            render: menu::render_context_sub_trigger,
            a11y_role: Some("menuitem"),
            has_icon: true,
        },
        ("src/components/ui/select.tsx", "Select") => ComponentDef {
            render: select::render_root,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/select.tsx", "SelectTrigger") => ComponentDef {
            render: select::render_trigger,
            a11y_role: Some("combobox"),
            has_icon: true, // chevron glyph
        },
        ("src/components/ui/select.tsx", "SelectValue") => ComponentDef {
            render: select::render_value,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/select.tsx", "SelectContent") => ComponentDef {
            render: select::render_content,
            a11y_role: Some("listbox"),
            has_icon: false,
        },
        ("src/components/ui/select.tsx", "SelectItem") => ComponentDef {
            render: select::render_item,
            a11y_role: Some("option"),
            has_icon: true, // check glyph when selected
        },
        ("src/components/ui/autocomplete.tsx", "Autocomplete") => ComponentDef {
            render: autocomplete::render_root,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/autocomplete.tsx", "AutocompleteInput") => ComponentDef {
            render: autocomplete::render_input,
            a11y_role: Some("combobox"),
            has_icon: false,
        },
        ("src/components/ui/autocomplete.tsx", "AutocompletePopup") => ComponentDef {
            render: autocomplete::render_popup,
            a11y_role: Some("listbox"),
            has_icon: false,
        },
        ("src/components/ui/autocomplete.tsx", "AutocompleteItem") => ComponentDef {
            render: autocomplete::render_item,
            a11y_role: Some("option"),
            has_icon: false,
        },
        ("src/components/ui/autocomplete.tsx", "AutocompleteGroup") => ComponentDef {
            render: autocomplete::render_group,
            a11y_role: Some("group"),
            has_icon: false,
        },
        ("src/components/ui/autocomplete.tsx", "AutocompleteCollection")
        | ("src/components/ui/autocomplete.tsx", "AutocompleteTrigger")
        | ("src/components/ui/autocomplete.tsx", "AutocompleteListVirtualized") => ComponentDef {
            render: autocomplete::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/autocomplete.tsx", "AutocompleteGroupLabel")
        | ("src/components/ui/autocomplete.tsx", "AutocompleteListHeading") => ComponentDef {
            render: autocomplete::render_group_label,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/autocomplete.tsx", "AutocompleteEmpty") => ComponentDef {
            render: autocomplete::render_empty,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/autocomplete.tsx", "AutocompleteList") => ComponentDef {
            render: autocomplete::render_list,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/autocomplete.tsx", "AutocompleteClear") => ComponentDef {
            render: autocomplete::render_clear,
            a11y_role: Some("button"),
            has_icon: true,
        },
        ("src/components/ui/command.tsx", "CommandDialog")
        | ("src/components/ui/command.tsx", "CommandDialogTrigger")
        | ("src/components/ui/command.tsx", "CommandDialogBackdrop")
        | ("src/components/ui/command.tsx", "CommandDialogViewport")
        | ("src/components/ui/command.tsx", "Command")
        | ("src/components/ui/command.tsx", "CommandPanel")
        | ("src/components/ui/command.tsx", "CommandCollection")
        | ("src/components/ui/command.tsx", "CommandListVirtualized") => ComponentDef {
            render: command::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/command.tsx", "CommandGroup") => ComponentDef {
            render: command::render_group,
            a11y_role: Some("group"),
            has_icon: false,
        },
        ("src/components/ui/command.tsx", "CommandDialogPopup") => ComponentDef {
            render: command::render_dialog_popup,
            a11y_role: Some("dialog"),
            has_icon: false,
        },
        ("src/components/ui/command.tsx", "CommandInput") => ComponentDef {
            render: command::render_input,
            a11y_role: Some("textbox"),
            has_icon: true, // search glyph
        },
        ("src/components/ui/command.tsx", "CommandList") => ComponentDef {
            render: command::render_list,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/command.tsx", "CommandListHeading")
        | ("src/components/ui/command.tsx", "CommandGroupLabel") => ComponentDef {
            render: command::render_group_label,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/command.tsx", "CommandItem") => ComponentDef {
            render: command::render_item,
            a11y_role: Some("option"),
            has_icon: false,
        },
        ("src/components/ui/command.tsx", "CommandShortcut") => ComponentDef {
            render: command::render_shortcut,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/command.tsx", "CommandFooter") => ComponentDef {
            render: command::render_footer,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/command.tsx", "CommandFooterAction") => ComponentDef {
            render: command::render_footer_action,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/switch.tsx", "Switch") => ComponentDef {
            render: switch::render_switch,
            a11y_role: Some("switch"),
            has_icon: false,
        },
        ("src/components/ui/toggle.tsx", "Toggle") => ComponentDef {
            render: toggle::render_toggle,
            a11y_role: Some("button"),
            has_icon: false,
        },
        ("src/components/ui/toggle-group.tsx", "ToggleGroup") => ComponentDef {
            render: toggle::render_toggle_group,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/toggle-group.tsx", "Toggle")
        | ("src/components/ui/toggle-group.tsx", "ToggleGroupItem") => ComponentDef {
            render: toggle::render_toggle_group_item,
            a11y_role: Some("button"),
            has_icon: false,
        },
        ("src/components/ui/show-more-button.tsx", "ShowMoreButton") => ComponentDef {
            render: show_more::render_show_more,
            a11y_role: Some("button"),
            has_icon: true,
        },
        ("src/components/ui/refresh-icon.tsx", "RefreshIcon") => ComponentDef {
            render: refresh_icon::render_refresh_icon,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/ui/collapsible-section-header.tsx", "CollapsibleSectionHeader") => {
            ComponentDef {
                render: collapsible::render_collapsible_header,
                a11y_role: Some("button"),
                has_icon: true,
            }
        }
        ("src/components/ui/empty.tsx", "Empty") => ComponentDef {
            render: empty::render_empty,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/empty.tsx", "EmptyHeader") => ComponentDef {
            render: empty::render_empty_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/empty.tsx", "EmptyMedia") => ComponentDef {
            render: empty::render_empty_media,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/empty.tsx", "EmptyTitle") => ComponentDef {
            render: empty::render_empty_title,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/empty.tsx", "EmptyDescription") => ComponentDef {
            render: empty::render_empty_description,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/empty.tsx", "EmptyContent") => ComponentDef {
            render: empty::render_empty_content,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/scroll-area.tsx", "ScrollArea") => ComponentDef {
            render: scroll_area::render_scroll_area,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/scroll-area.tsx", "ScrollBar") => ComponentDef {
            render: scroll_area::render_scroll_bar,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/middle-truncate.tsx", "MiddleTruncate") => ComponentDef {
            render: middle_truncate::render_middle_truncate,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/toast.tsx", "ToastFixture") => ComponentDef {
            render: toast::render_toast_fixture,
            a11y_role: None,
            has_icon: true, // type icon + dismiss glyph
        },
        ("src/components/ui/toast.tsx", "ToastProvider") => ComponentDef {
            render: toast::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/sidebar.tsx", "SidebarProvider") => ComponentDef {
            render: sidebar::render_sidebar_provider,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/sidebar.tsx", "Sidebar") => ComponentDef {
            render: sidebar::render_sidebar,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/sidebar.tsx", "SidebarHeader") => ComponentDef {
            render: sidebar::render_sidebar_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/sidebar.tsx", "SidebarFooter") => ComponentDef {
            render: sidebar::render_sidebar_footer,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/sidebar.tsx", "SidebarContent") => ComponentDef {
            render: sidebar::render_sidebar_content,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/sidebar.tsx", "SidebarGroup") => ComponentDef {
            render: sidebar::render_sidebar_group,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/sidebar.tsx", "SidebarMenu") => ComponentDef {
            render: sidebar::render_sidebar_menu,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/sidebar.tsx", "SidebarMenuItem") => ComponentDef {
            render: sidebar::render_sidebar_menu_item,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/sidebar.tsx", "SidebarMenuSubItem") => ComponentDef {
            render: sidebar::render_sidebar_menu_sub_item,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/sidebar.tsx", "SidebarMenuButton") => ComponentDef {
            render: sidebar::render_sidebar_menu_button,
            a11y_role: Some("button"),
            has_icon: false,
        },
        ("src/components/ui/sidebar.tsx", "SidebarMenuSub") => ComponentDef {
            render: sidebar::render_sidebar_menu_sub,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/sidebar.tsx", "SidebarMenuSubButton") => ComponentDef {
            render: sidebar::render_sidebar_menu_sub_button,
            a11y_role: Some("link"),
            has_icon: false,
        },
        ("src/components/ui/sidebar.tsx", "SidebarInset") => ComponentDef {
            render: sidebar::render_sidebar_inset,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/sidebar.tsx", "SidebarInput") => ComponentDef {
            render: sidebar::render_sidebar_input,
            a11y_role: None,
            has_icon: false,
        },
        // issue #937 — shared (non-`ui/`) components.
        ("src/components/WorkspaceBreadcrumb.tsx", "WorkspaceBreadcrumb") => ComponentDef {
            render: breadcrumb::render,
            a11y_role: Some("navigation"),
            has_icon: false,
        },
        ("src/components/WorkspaceBreadcrumb.tsx", "WorkspaceBreadcrumbItem") => ComponentDef {
            render: breadcrumb::render_item,
            a11y_role: Some("listitem"),
            has_icon: false,
        },
        ("src/components/WorkspaceBreadcrumb.tsx", "WorkspaceBreadcrumbText") => ComponentDef {
            render: breadcrumb::render_text,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/WorkspaceBreadcrumb.tsx", "WorkspaceBreadcrumbSeparator") => {
            ComponentDef {
                render: breadcrumb::render_separator,
                a11y_role: None,
                has_icon: false,
            }
        }
        ("src/components/agentIdentityIcon.tsx", "AgentIdentityIcon") => ComponentDef {
            render: agent_status::render_identity,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/AgentStatusBadge.tsx", "AgentStatusBadge") => ComponentDef {
            render: agent_status::render_badge,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — shell chrome surfaces (story fixtures).
        ("src/shell/TabStrip.tsx", "TabStripFixture") => ComponentDef {
            render: tab_strip::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — goto picker fixture (ui.goto-picker).
        ("src/shell/GotoDialog.tsx", "GotoDialogFixture") => ComponentDef {
            render: goto_picker::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/GotoDialog.tsx", "GotoBody") => ComponentDef {
            render: goto_picker::render_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/shell/GotoDialog.tsx", "GotoRowBody") => ComponentDef {
            render: goto_picker::render_row_body,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/GotoDialog.tsx", "GotoGlyph") => ComponentDef {
            render: goto_picker::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/GotoDialog.tsx", "GotoFooterHint") => ComponentDef {
            render: goto_picker::render_footer_hint,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — command palette fixture (ui.command-palette).
        ("src/shell/CommandMenu.tsx", "CommandMenuFixture") => ComponentDef {
            render: command_menu::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/CommandMenu.tsx", "PaletteBody") => ComponentDef {
            render: command_menu::render_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/shell/CommandMenu.tsx", "PaletteItemBody") => ComponentDef {
            render: command_menu::render_item_body,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/CommandMenu.tsx", "PaletteGlyph") => ComponentDef {
            render: command_menu::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/CommandMenu.tsx", "PaletteFooterHint") => ComponentDef {
            render: command_menu::render_footer_hint,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — notice toasts fixture (attention.notices).
        ("src/shell/NoticeToasts.tsx", "NoticesFixture") => ComponentDef {
            render: notice_toasts::render_notices_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — workspace canvas fixture (ui.panegrid).
        ("src/shell/WorkspaceCanvas.tsx", "PaneGridFixture") => ComponentDef {
            render: pane_grid::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/WorkspaceCanvas.tsx", "PaneGridActionGlyph") => ComponentDef {
            render: pane_grid::render_action_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — machines plugin surface fixture (machines.surface).
        ("src/components/MachinesSurface.tsx", "MachinesSurfaceFixture") => ComponentDef {
            render: machines_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — workspace sidebar fixture (ui.sidebar).
        ("src/shell/WorkspaceSidebar.tsx", "SidebarFixture") => ComponentDef {
            render: workspace_sidebar::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — mcp plugin surface fixture (mcp.surface).
        ("src/components/McpSurface.tsx", "McpSurfaceFixture") => ComponentDef {
            render: mcp_surface::render_fixture,
            a11y_role: None,
            has_icon: false,
        },
        // issue #1015 — worktrees surface product leg (canonical
        // `WorktreesSurface`, #114/#333). No story fixture exists
        // canonically; `render` takes the host prop bag directly.
        ("src/components/WorktreesSurface.tsx", "WorktreesSurface")
        | ("src/components/WorktreesSurface.tsx", "WorktreesSurfaceFixture") => ComponentDef {
            render: worktrees_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/WorktreesSurface.tsx", "WorktreesGlyph") => ComponentDef {
            render: worktrees_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/WorktreesSurface.tsx", "WorktreesDialogBody") => ComponentDef {
            render: worktrees_surface::render_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        // issue #937 — product dialogs (static prop-driven render).
        ("src/components/RenameDialog.tsx", "RenameDialog")
        | ("src/components/RenameDialog.tsx", "RenameDialogFixture") => ComponentDef {
            render: dialogs::render_rename,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/MachineDialog.tsx", "MachineDialog")
        | ("src/components/MachineDialog.tsx", "MachineDialogFixture") => ComponentDef {
            render: dialogs::render_machine,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/PaneDetailsDialog.tsx", "PaneDetailsDialog")
        | ("src/components/PaneDetailsDialog.tsx", "PaneDetailsDialogFixture") => ComponentDef {
            render: dialogs::render_details,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/PaneDetailsDialog.tsx", "Field") => ComponentDef {
            render: dialogs::render_field,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/PaneDetailsDialog.tsx", "DetailsSection") => ComponentDef {
            render: dialogs::render_details_section,
            a11y_role: None,
            has_icon: false,
        },

        ("src/components/PaneMessageDialog.tsx", "PaneMessageDialog")
        | ("src/components/PaneMessageDialog.tsx", "PaneMessageDialogFixture") => ComponentDef {
            render: dialogs::render_message,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/PaneCopyDialog.tsx", "PaneCopyDialog")
        | ("src/components/PaneCopyDialog.tsx", "PaneCopyDialogFixture") => ComponentDef {
            render: dialogs::render_copy,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/PaneCopyDialog.tsx", "CopyDialogBody") => ComponentDef {
            render: dialogs::render_copy_body,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — shell chrome rows (static prop-driven render).
        ("src/shell/WorkspaceRow.tsx", "WorkspaceRow") => ComponentDef {
            render: shell_rows::render_workspace_row,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/AgentRow.tsx", "AgentRow") => ComponentDef {
            render: shell_rows::render_agent_row,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/AgentHoverCard.tsx", "AgentHoverCard") => ComponentDef {
            render: shell_rows::render_agent_hover_card,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/GotoDialog.tsx", "GotoDialog") => ComponentDef {
            render: goto_dialog::render,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/CommandMenu.tsx", "CommandMenu") => ComponentDef {
            render: command_menu::render,
            a11y_role: None,
            has_icon: true,
        },
        // `settings_modal::render` was retired by the #939 settings
        // port; the base export resolves through the fixture renderer
        // with default props (general section), matching the story.
        ("src/shell/SettingsModal.tsx", "SettingsModal") => ComponentDef {
            render: settings_modal::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — usage surface fixture (usage.surface).
        ("src/components/UsageSurface.tsx", "UsageSurfaceFixture") => ComponentDef {
            render: usage_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/UsageSurface.tsx", "UsageGlyph") => ComponentDef {
            render: usage_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/UsageSurface.tsx", "QuotaBody") => ComponentDef {
            render: usage_surface::render_quota_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/UsageSurface.tsx", "QuotaProviderCard") => ComponentDef {
            render: usage_surface::render_provider_card,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/UsageSurface.tsx", "QuotaHubCard") => ComponentDef {
            render: usage_surface::render_hub_card,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/UsageSurface.tsx", "UsageBody") => ComponentDef {
            render: usage_surface::render_usage_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/UsageSurface.tsx", "CacheTokenRow") => ComponentDef {
            render: usage_surface::render_cache_token_row,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/UsageSurface.tsx", "TotalsGrid") => ComponentDef {
            render: usage_surface::render_totals_grid,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/UsageSurface.tsx", "CostBody") => ComponentDef {
            render: usage_surface::render_cost_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/UsageSurface.tsx", "CostTotals") => ComponentDef {
            render: usage_surface::render_cost_totals,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/UsageSurface.tsx", "DivergenceBody") => ComponentDef {
            render: usage_surface::render_divergence_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/UsageSurface.tsx", "DivergenceRow") => ComponentDef {
            render: usage_surface::render_divergence_row,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — automations plugin surface fixture
        // (automations.surface).
        ("src/components/AutomationsSurface.tsx", "AutomationsSurfaceFixture") => ComponentDef {
            render: automations_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/AutomationsSurface.tsx", "AutomationsGlyph") => ComponentDef {
            render: automations_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — conversations plugin surface fixture
        // (conversations.surface).
        ("src/components/ConversationsSurface.tsx", "ConversationsSurfaceFixture") => ComponentDef {
            render: conversations_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/ConversationsSurface.tsx", "ConversationsGlyph") => ComponentDef {
            render: conversations_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — handoffs plugin surface fixture
        // (handoffs.surface).
        ("src/components/HandoffsSurface.tsx", "HandoffsSurfaceFixture") => ComponentDef {
            render: handoffs_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/HandoffsSurface.tsx", "HandoffsGlyph") => ComponentDef {
            render: handoffs_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/HandoffsSurface.tsx", "MutationDialogBody") => ComponentDef {
            render: handoffs_surface::render_mutation_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — artifacts plugin surface fixture
        // (artifacts.surface).
        ("src/components/ArtifactsSurface.tsx", "ArtifactsSurfaceFixture") => ComponentDef {
            render: artifacts_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/ArtifactsSurface.tsx", "ArtifactsGlyph") => ComponentDef {
            render: artifacts_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/ArtifactsSurface.tsx", "MutationDialogBody") => ComponentDef {
            render: artifacts_surface::render_mutation_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ArtifactsSurface.tsx", "RegisterDialogBody") => ComponentDef {
            render: artifacts_surface::render_register_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ArtifactsSurface.tsx", "GcDialogBody") => ComponentDef {
            render: artifacts_surface::render_gc_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — checkpoints plugin surface fixture
        // (checkpoints.surface).
        ("src/components/CheckpointsSurface.tsx", "CheckpointsSurfaceFixture") => ComponentDef {
            render: checkpoints_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — controls plugin surface fixture
        // (controls.surface).
        ("src/components/ControlsSurface.tsx", "ControlsSurfaceFixture") => ComponentDef {
            render: controls_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/ControlsSurface.tsx", "ControlsGlyph") => ComponentDef {
            render: controls_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/ControlsSurface.tsx", "CommandDialogBody") => ComponentDef {
            render: controls_surface::render_command_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ControlsSurface.tsx", "InterruptDialogBody") => ComponentDef {
            render: controls_surface::render_interrupt_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ControlsSurface.tsx", "WaitDialogBody") => ComponentDef {
            render: controls_surface::render_wait_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ControlsSurface.tsx", "StartDialogBody") => ComponentDef {
            render: controls_surface::render_start_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — textgen plugin surface fixture
        // (textgen.surface).
        ("src/components/TextGenSurface.tsx", "TextGenSurfaceFixture") => ComponentDef {
            render: textgen_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/TextGenSurface.tsx", "TextGenGlyph") => ComponentDef {
            render: textgen_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — projects scripts surface fixture
        // (projects.scripts).
        ("src/components/ProjectScriptsSurface.tsx", "ProjectScriptsSurfaceFixture") => ComponentDef {
            render: project_scripts_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/ProjectScriptsSurface.tsx", "ProjectScriptsGlyph") => ComponentDef {
            render: project_scripts_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — sessions plugin surface fixture
        // (sessions.surface; contract herdr-plugins.session/v1).
        ("src/components/SessionsSurface.tsx", "SessionsSurfaceFixture") => ComponentDef {
            render: sessions_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/SessionsSurface.tsx", "SessionDialogBody") => ComponentDef {
            render: sessions_surface::render_session_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — projects registry surface fixture
        // (projects.registry).
        ("src/components/ProjectsSurface.tsx", "ProjectsSurfaceFixture") => ComponentDef {
            render: projects_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — legacy `surfaces.projects` seeded-fixture
        // envelope (capability/list.generatedAt props) adapted onto
        // the registry renderer.
        ("src/components/ProjectsSurface.tsx", "ProjectsSurfaceStoryFixture") => ComponentDef {
            render: projects_surface::render_story_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/ProjectsSurface.tsx", "ProjectsGlyph") => ComponentDef {
            render: projects_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — secrets plugin surface fixture
        // (secrets.surface).
        ("src/components/SecretsSurface.tsx", "SecretsSurfaceFixture") => ComponentDef {
            render: secrets_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/SecretsSurface.tsx", "SecretsGlyph") => ComponentDef {
            render: secrets_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — settings modal fixture (settings.general /
        // settings.terminal / settings.launch-login).
        ("src/shell/SettingsModal.tsx", "SettingsModalFixture") => ComponentDef {
            render: settings_modal::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/SettingsModal.tsx", "SettingsGlyph") => ComponentDef {
            render: settings_modal::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — git surface fixture.
        ("src/components/GitSurface.tsx", "GitSurfaceFixture") => ComponentDef {
            render: git_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        _ => return None,
    };
    Some(def)
}

pub mod agent_status;
pub mod artifacts_surface;
pub mod alert;
pub mod automations_surface;
pub mod autocomplete;
pub mod badge;
pub mod breadcrumb;
pub mod button;
pub mod checkpoints_surface;
pub mod collapsible;
pub mod command;
pub mod command_menu;
pub mod controls_surface;
pub mod conversations_surface;
pub mod dialog;
pub mod dialogs;
pub mod empty;
pub mod goto_dialog;
pub mod goto_picker;
pub mod git_surface;
pub mod handoffs_surface;
pub mod input;
pub mod kbd;
pub mod machines_surface;
pub mod mcp_surface;
pub mod menu;
pub mod middle_truncate;
pub mod notice_toasts;
pub mod overlay;
pub mod pane_grid;
pub mod popover;
pub mod project_scripts_surface;
pub mod projects_surface;
pub mod refresh_icon;
pub mod scroll_area;
pub mod secrets_surface;
pub mod select;
pub mod separator;
pub mod sessions_surface;
pub mod settings_modal;
pub mod sheet;
pub mod shell_rows;
pub mod show_more;
pub mod sidebar;
pub mod skeleton;
pub mod spinner;
pub mod surface;
pub mod switch;
pub mod tab_strip;
pub mod textgen_surface;
pub mod theme_tiles;
pub mod toast;
pub mod toggle;
pub mod tooltip;
pub mod usage_surface;
pub mod workspace_sidebar;
pub mod worktrees_surface;
