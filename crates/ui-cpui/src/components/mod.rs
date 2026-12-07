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
        ("src/components/ui/part01/button.tsx", "Button") => ComponentDef {
            render: button::render,
            a11y_role: Some("button"),
            has_icon: false,
        },
        ("src/components/ui/part01/alert.tsx", "Alert") => ComponentDef {
            render: alert::render_alert,
            a11y_role: Some("alert"),
            has_icon: false,
        },
        ("src/components/ui/part01/alert.tsx", "AlertTitle")
        | ("src/components/ui/part01/alert.tsx", "AlertDescription")
        | ("src/components/ui/part01/alert.tsx", "AlertAction") => ComponentDef {
            render: alert::render_slot,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/input.tsx", "Input") => ComponentDef {
            render: input::render,
            a11y_role: Some("textbox"),
            has_icon: false,
        },
        // The Web `Textarea` maps to the input port (`rows`/resize are
        // recorded diffs — same convention as `dialogs.rs`); its
        // accessible name falls back to `textContent` (the value),
        // unlike `<input>`'s `placeholder` fallback.
        ("src/components/ui/part02/input.tsx", "Textarea") => ComponentDef {
            render: input::render_textarea,
            a11y_role: Some("textbox"),
            has_icon: false,
        },
        ("src/components/ui/part03/spinner.tsx", "Spinner") => ComponentDef {
            render: spinner::render,
            a11y_role: Some("status"),
            has_icon: true,
        },
        ("src/components/part04/surfaceLayout.tsx", "SurfaceLoadingRows") => ComponentDef {
            render: surface::render_loading_rows,
            a11y_role: Some("status"),
            has_icon: false,
        },
        ("src/components/part04/surfaceLayout.tsx", "SurfaceSkeletonRows") => ComponentDef {
            render: surface::render_skeleton_rows,
            a11y_role: Some("status"),
            has_icon: false,
        },
        // issue #937 — remaining surfaceLayout variants.
        ("src/components/part04/surfaceLayout.tsx", "SurfacePanelHeader") => ComponentDef {
            render: surface::render_panel_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part04/surfaceLayout.tsx", "SurfaceSection") => ComponentDef {
            render: surface::render_section,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part04/surfaceLayout.tsx", "SurfaceDetailsSection") => ComponentDef {
            render: surface::render_details_section,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part04/surfaceLayout.tsx", "SurfaceGroupHeader") => ComponentDef {
            render: surface::render_group_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part04/surfaceLayout.tsx", "SurfaceGroup") => ComponentDef {
            render: surface::render_group,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part04/surfaceLayout.tsx", "SurfaceRow") => ComponentDef {
            render: surface::render_row,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part04/surfaceLayout.tsx", "SurfaceLoadingRow") => ComponentDef {
            render: surface::render_loading_row,
            a11y_role: Some("status"),
            has_icon: false,
        },
        ("src/components/part04/surfaceLayout.tsx", "SurfaceNote") => ComponentDef {
            render: surface::render_note,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part04/surfaceLayout.tsx", "SurfaceEmpty") => ComponentDef {
            render: surface::render_surface_empty,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part04/surfaceLayout.tsx", "MutationFeedback") => ComponentDef {
            render: surface::render_mutation_feedback,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part03/ThemeModeTiles.tsx", "ThemeModeTiles")
        | ("src/components/part03/ThemeModeTiles.tsx", "ThemeModeTilesFixture") => ComponentDef {
            render: theme_tiles::render_tiles,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part04/agentIcons.tsx", "AgentProviderIcon") => ComponentDef {
            render: agent_status::render_provider_icon,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/ui/part01/badge.tsx", "Badge") => ComponentDef {
            render: badge::render,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part04/status-badge.tsx", "StatusBadge") => ComponentDef {
            render: badge::render_status,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/kbd.tsx", "Kbd") => ComponentDef {
            render: kbd::render,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/kbd.tsx", "KbdGroup") => ComponentDef {
            render: kbd::render_group,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/separator.tsx", "Separator") => ComponentDef {
            render: separator::render,
            a11y_role: Some("separator"),
            has_icon: false,
        },
        ("src/components/ui/part03/skeleton.tsx", "Skeleton") => ComponentDef {
            render: skeleton::render,
            a11y_role: None,
            has_icon: false,
        },
        // issue #931 — overlay/form primitives.
        ("src/components/ui/part02/dialog.tsx", "Dialog")
        | ("src/components/ui/part02/dialog.tsx", "DialogPortal")
        | ("src/components/ui/part02/dialog.tsx", "DialogViewport")
        | ("src/components/ui/part02/dialog.tsx", "DialogTrigger")
        | ("src/components/ui/part02/dialog.tsx", "DialogClose") => ComponentDef {
            render: dialog::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/dialog.tsx", "DialogPopup")
        | ("src/components/ui/part02/dialog.tsx", "DialogContent") => ComponentDef {
            render: dialog::render_popup,
            a11y_role: Some("dialog"),
            has_icon: true, // close glyph
        },
        ("src/components/ui/part02/dialog.tsx", "DialogHeader") => ComponentDef {
            render: dialog::render_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/dialog.tsx", "DialogFooter") => ComponentDef {
            render: dialog::render_footer,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/dialog.tsx", "DialogTitle") => ComponentDef {
            render: dialog::render_title,
            a11y_role: Some("heading"),
            has_icon: false,
        },
        ("src/components/ui/part02/dialog.tsx", "DialogDescription") => ComponentDef {
            render: dialog::render_description,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/dialog.tsx", "DialogPanel") => ComponentDef {
            render: dialog::render_panel,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/dialog.tsx", "DialogAction") => ComponentDef {
            render: dialog::render_action,
            a11y_role: Some("button"),
            has_icon: false,
        },
        ("src/components/ui/part02/popover.tsx", "Popover")
        | ("src/components/ui/part02/popover.tsx", "PopoverTrigger")
        | ("src/components/ui/part02/popover.tsx", "PopoverClose") => ComponentDef {
            render: popover::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/popover.tsx", "PopoverPopup")
        | ("src/components/ui/part02/popover.tsx", "PopoverContent") => ComponentDef {
            render: popover::render_popup,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/popover.tsx", "PopoverTitle") => ComponentDef {
            render: popover::render_title,
            a11y_role: Some("heading"),
            has_icon: false,
        },
        ("src/components/ui/part04/tooltip.tsx", "Tooltip")
        | ("src/components/ui/part04/tooltip.tsx", "TooltipTrigger")
        | ("src/components/ui/part04/tooltip.tsx", "TooltipScrollDismissArea") => ComponentDef {
            render: tooltip::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part04/tooltip.tsx", "TooltipPopup") => ComponentDef {
            render: tooltip::render_popup,
            a11y_role: Some("tooltip"),
            has_icon: false,
        },
        ("src/components/ui/part03/sheet.tsx", "Sheet")
        | ("src/components/ui/part03/sheet.tsx", "SheetPortal")
        | ("src/components/ui/part03/sheet.tsx", "SheetBackdrop")
        | ("src/components/ui/part03/sheet.tsx", "SheetOverlay")
        | ("src/components/ui/part03/sheet.tsx", "SheetViewport") => ComponentDef {
            render: sheet::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/sheet.tsx", "SheetPopup")
        | ("src/components/ui/part03/sheet.tsx", "SheetContent") => ComponentDef {
            render: sheet::render_popup,
            a11y_role: Some("dialog"),
            has_icon: true, // close glyph
        },
        ("src/components/ui/part03/sheet.tsx", "SheetHeader") => ComponentDef {
            render: sheet::render_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/sheet.tsx", "SheetTitle") => ComponentDef {
            render: sheet::render_title,
            a11y_role: Some("heading"),
            has_icon: false,
        },
        ("src/components/ui/part03/sheet.tsx", "SheetDescription") => ComponentDef {
            render: sheet::render_description,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/menu.tsx", "Menu")
        | ("src/components/ui/part02/menu.tsx", "DropdownMenu")
        | ("src/components/ui/part02/menu.tsx", "MenuTrigger")
        | ("src/components/ui/part02/menu.tsx", "DropdownMenuTrigger")
        | ("src/components/ui/part02/menu.tsx", "DropdownMenuGroup")
        | ("src/components/ui/part02/menu.tsx", "MenuSub")
        | ("src/components/ui/part02/menu.tsx", "DropdownMenuSub")
        | ("src/components/ui/part02/menu.tsx", "MenuSearchInput") => ComponentDef {
            render: menu::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/menu.tsx", "MenuGroup") => ComponentDef {
            render: menu::render_group,
            a11y_role: Some("group"),
            has_icon: false,
        },
        ("src/components/ui/part02/menu.tsx", "MenuPopup")
        | ("src/components/ui/part02/menu.tsx", "DropdownMenuContent") => ComponentDef {
            render: menu::render_popup,
            a11y_role: Some("menu"),
            has_icon: false,
        },
        ("src/components/ui/part02/menu.tsx", "MenuSubPopup")
        | ("src/components/ui/part02/menu.tsx", "DropdownMenuSubContent") => ComponentDef {
            render: menu::render_sub_popup,
            a11y_role: Some("menu"),
            has_icon: false,
        },
        ("src/components/ui/part02/menu.tsx", "MenuItem")
        | ("src/components/ui/part02/menu.tsx", "DropdownMenuItem") => ComponentDef {
            render: menu::render_item,
            a11y_role: Some("menuitem"),
            has_icon: false,
        },
        ("src/components/ui/part02/menu.tsx", "MenuItemLabel") => ComponentDef {
            render: menu::render_item_label,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/menu.tsx", "MenuSubTrigger")
        | ("src/components/ui/part02/menu.tsx", "DropdownMenuSubTrigger") => ComponentDef {
            render: menu::render_sub_trigger,
            a11y_role: Some("menuitem"),
            has_icon: true, // chevron glyph
        },
        ("src/components/ui/part02/menu.tsx", "MenuCheckboxItem")
        | ("src/components/ui/part02/menu.tsx", "DropdownMenuCheckboxItem") => ComponentDef {
            render: menu::render_checkbox_item,
            a11y_role: Some("menuitemcheckbox"),
            has_icon: false,
        },
        ("src/components/ui/part02/menu.tsx", "MenuRadioGroup") => ComponentDef {
            render: menu::render_radio_group,
            a11y_role: Some("group"),
            has_icon: false,
        },
        ("src/components/ui/part02/menu.tsx", "DropdownMenuRadioGroup") => ComponentDef {
            render: menu::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/menu.tsx", "MenuRadioItem")
        | ("src/components/ui/part02/menu.tsx", "DropdownMenuRadioItem") => ComponentDef {
            render: menu::render_radio_item,
            a11y_role: Some("menuitemradio"),
            has_icon: false,
        },
        ("src/components/ui/part02/menu.tsx", "MenuRadioItemIndicator") => ComponentDef {
            render: menu::render_radio_indicator,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/ui/part02/menu.tsx", "MenuGroupLabel")
        | ("src/components/ui/part02/menu.tsx", "DropdownMenuLabel") => ComponentDef {
            render: menu::render_group_label,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/menu.tsx", "MenuSeparator")
        | ("src/components/ui/part02/menu.tsx", "DropdownMenuSeparator") => ComponentDef {
            render: menu::render_separator,
            a11y_role: Some("separator"),
            has_icon: false,
        },
        ("src/components/ui/part02/menu.tsx", "MenuShortcut")
        | ("src/components/ui/part02/menu.tsx", "DropdownMenuShortcut") => ComponentDef {
            render: menu::render_shortcut,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/menu.tsx", "MenuItemDetail") => ComponentDef {
            render: menu::render_item_detail,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part01/context-menu.tsx", "ContextMenu")
        | ("src/components/ui/part01/context-menu.tsx", "ContextMenuSub") => ComponentDef {
            render: menu::render_context_root,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part01/context-menu.tsx", "ContextMenuTrigger") => ComponentDef {
            render: menu::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part01/context-menu.tsx", "ContextMenuContent")
        | ("src/components/ui/part01/context-menu.tsx", "ContextMenuSubPopup") => ComponentDef {
            render: menu::render_context_content,
            a11y_role: Some("menu"),
            has_icon: false,
        },
        ("src/components/ui/part01/context-menu.tsx", "ContextMenuItem") => ComponentDef {
            render: menu::render_context_item,
            a11y_role: Some("menuitem"),
            has_icon: false,
        },
        ("src/components/ui/part01/context-menu.tsx", "ContextMenuSeparator") => ComponentDef {
            render: menu::render_context_separator,
            a11y_role: Some("separator"),
            has_icon: false,
        },
        ("src/components/ui/part01/context-menu.tsx", "ContextMenuSubTrigger") => ComponentDef {
            render: menu::render_context_sub_trigger,
            a11y_role: Some("menuitem"),
            has_icon: true,
        },
        ("src/components/ui/part03/select.tsx", "Select") => ComponentDef {
            render: select::render_root,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/select.tsx", "SelectTrigger") => ComponentDef {
            render: select::render_trigger,
            a11y_role: Some("combobox"),
            has_icon: true, // chevron glyph
        },
        ("src/components/ui/part03/select.tsx", "SelectValue") => ComponentDef {
            render: select::render_value,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/select.tsx", "SelectContent") => ComponentDef {
            render: select::render_content,
            a11y_role: Some("listbox"),
            has_icon: false,
        },
        ("src/components/ui/part03/select.tsx", "SelectItem") => ComponentDef {
            render: select::render_item,
            a11y_role: Some("option"),
            has_icon: true, // check glyph when selected
        },
        ("src/components/ui/part01/autocomplete.tsx", "Autocomplete") => ComponentDef {
            render: autocomplete::render_root,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part01/autocomplete.tsx", "AutocompleteInput") => ComponentDef {
            render: autocomplete::render_input,
            a11y_role: Some("combobox"),
            has_icon: false,
        },
        ("src/components/ui/part01/autocomplete.tsx", "AutocompletePopup") => ComponentDef {
            render: autocomplete::render_popup,
            a11y_role: Some("listbox"),
            has_icon: false,
        },
        ("src/components/ui/part01/autocomplete.tsx", "AutocompleteItem") => ComponentDef {
            render: autocomplete::render_item,
            a11y_role: Some("option"),
            has_icon: false,
        },
        ("src/components/ui/part01/autocomplete.tsx", "AutocompleteGroup") => ComponentDef {
            render: autocomplete::render_group,
            a11y_role: Some("group"),
            has_icon: false,
        },
        ("src/components/ui/part01/autocomplete.tsx", "AutocompleteCollection")
        | ("src/components/ui/part01/autocomplete.tsx", "AutocompleteTrigger")
        | ("src/components/ui/part01/autocomplete.tsx", "AutocompleteListVirtualized") => ComponentDef {
            render: autocomplete::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part01/autocomplete.tsx", "AutocompleteGroupLabel")
        | ("src/components/ui/part01/autocomplete.tsx", "AutocompleteListHeading") => ComponentDef {
            render: autocomplete::render_group_label,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part01/autocomplete.tsx", "AutocompleteEmpty") => ComponentDef {
            render: autocomplete::render_empty,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part01/autocomplete.tsx", "AutocompleteList") => ComponentDef {
            render: autocomplete::render_list,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part01/autocomplete.tsx", "AutocompleteClear") => ComponentDef {
            render: autocomplete::render_clear,
            a11y_role: Some("button"),
            has_icon: true,
        },
        ("src/components/ui/part01/command.tsx", "CommandDialog")
        | ("src/components/ui/part01/command.tsx", "CommandDialogTrigger")
        | ("src/components/ui/part01/command.tsx", "CommandDialogBackdrop")
        | ("src/components/ui/part01/command.tsx", "CommandDialogViewport")
        | ("src/components/ui/part01/command.tsx", "Command")
        | ("src/components/ui/part01/command.tsx", "CommandPanel")
        | ("src/components/ui/part01/command.tsx", "CommandCollection")
        | ("src/components/ui/part01/command.tsx", "CommandListVirtualized") => ComponentDef {
            render: command::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part01/command.tsx", "CommandGroup") => ComponentDef {
            render: command::render_group,
            a11y_role: Some("group"),
            has_icon: false,
        },
        ("src/components/ui/part01/command.tsx", "CommandDialogPopup") => ComponentDef {
            render: command::render_dialog_popup,
            a11y_role: Some("dialog"),
            has_icon: false,
        },
        ("src/components/ui/part01/command.tsx", "CommandInput") => ComponentDef {
            render: command::render_input,
            a11y_role: Some("textbox"),
            has_icon: true, // search glyph
        },
        ("src/components/ui/part01/command.tsx", "CommandList") => ComponentDef {
            render: command::render_list,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part01/command.tsx", "CommandListHeading")
        | ("src/components/ui/part01/command.tsx", "CommandGroupLabel") => ComponentDef {
            render: command::render_group_label,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part01/command.tsx", "CommandItem") => ComponentDef {
            render: command::render_item,
            a11y_role: Some("option"),
            has_icon: false,
        },
        ("src/components/ui/part01/command.tsx", "CommandShortcut") => ComponentDef {
            render: command::render_shortcut,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part01/command.tsx", "CommandFooter") => ComponentDef {
            render: command::render_footer,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part01/command.tsx", "CommandFooterAction") => ComponentDef {
            render: command::render_footer_action,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part04/switch.tsx", "Switch") => ComponentDef {
            render: switch::render_switch,
            a11y_role: Some("switch"),
            has_icon: false,
        },
        ("src/components/ui/part04/toggle.tsx", "Toggle") => ComponentDef {
            render: toggle::render_toggle,
            a11y_role: Some("button"),
            has_icon: false,
        },
        ("src/components/ui/part04/toggle-group.tsx", "ToggleGroup") => ComponentDef {
            render: toggle::render_toggle_group,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part04/toggle-group.tsx", "Toggle")
        | ("src/components/ui/part04/toggle-group.tsx", "ToggleGroupItem") => ComponentDef {
            render: toggle::render_toggle_group_item,
            a11y_role: Some("button"),
            has_icon: false,
        },
        ("src/components/ui/part03/show_more_button.tsx", "ShowMoreButton") => ComponentDef {
            render: show_more::render_show_more,
            a11y_role: Some("button"),
            has_icon: true,
        },
        ("src/components/ui/part02/refresh-icon.tsx", "RefreshIcon") => ComponentDef {
            render: refresh_icon::render_refresh_icon,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/ui/part01/collapsible_section_header.tsx", "CollapsibleSectionHeader") => {
            ComponentDef {
                render: collapsible::render_collapsible_header,
                a11y_role: Some("button"),
                has_icon: true,
            }
        }
        ("src/components/ui/part02/empty.tsx", "Empty") => ComponentDef {
            render: empty::render_empty,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/empty.tsx", "EmptyHeader") => ComponentDef {
            render: empty::render_empty_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/empty.tsx", "EmptyMedia") => ComponentDef {
            render: empty::render_empty_media,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/empty.tsx", "EmptyTitle") => ComponentDef {
            render: empty::render_empty_title,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/empty.tsx", "EmptyDescription") => ComponentDef {
            render: empty::render_empty_description,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/empty.tsx", "EmptyContent") => ComponentDef {
            render: empty::render_empty_content,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/scroll-area.tsx", "ScrollArea") => ComponentDef {
            render: scroll_area::render_scroll_area,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/scroll-area.tsx", "ScrollBar") => ComponentDef {
            render: scroll_area::render_scroll_bar,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part02/middle-truncate.tsx", "MiddleTruncate") => ComponentDef {
            render: middle_truncate::render_middle_truncate,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part04/toast.tsx", "ToastFixture") => ComponentDef {
            render: toast::render_toast_fixture,
            a11y_role: None,
            has_icon: true, // type icon + dismiss glyph
        },
        ("src/components/ui/part04/toast.tsx", "ToastProvider") => ComponentDef {
            render: toast::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/sidebar.tsx", "SidebarProvider") => ComponentDef {
            render: sidebar::render_sidebar_provider,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/sidebar.tsx", "Sidebar") => ComponentDef {
            render: sidebar::render_sidebar,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/sidebar.tsx", "SidebarHeader") => ComponentDef {
            render: sidebar::render_sidebar_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/sidebar.tsx", "SidebarFooter") => ComponentDef {
            render: sidebar::render_sidebar_footer,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/sidebar.tsx", "SidebarContent") => ComponentDef {
            render: sidebar::render_sidebar_content,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/sidebar.tsx", "SidebarGroup") => ComponentDef {
            render: sidebar::render_sidebar_group,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/sidebar.tsx", "SidebarMenu") => ComponentDef {
            render: sidebar::render_sidebar_menu,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/sidebar.tsx", "SidebarMenuItem") => ComponentDef {
            render: sidebar::render_sidebar_menu_item,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/sidebar.tsx", "SidebarMenuSubItem") => ComponentDef {
            render: sidebar::render_sidebar_menu_sub_item,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/sidebar.tsx", "SidebarMenuButton") => ComponentDef {
            render: sidebar::render_sidebar_menu_button,
            a11y_role: Some("button"),
            has_icon: false,
        },
        ("src/components/ui/part03/sidebar.tsx", "SidebarMenuSub") => ComponentDef {
            render: sidebar::render_sidebar_menu_sub,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/sidebar.tsx", "SidebarMenuSubButton") => ComponentDef {
            render: sidebar::render_sidebar_menu_sub_button,
            a11y_role: Some("link"),
            has_icon: false,
        },
        ("src/components/ui/part03/sidebar.tsx", "SidebarInset") => ComponentDef {
            render: sidebar::render_sidebar_inset,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/part03/sidebar.tsx", "SidebarInput") => ComponentDef {
            render: sidebar::render_sidebar_input,
            a11y_role: None,
            has_icon: false,
        },
        // issue #937 — shared (non-`ui/`) components.
        ("src/components/part03/WorkspaceBreadcrumb.tsx", "WorkspaceBreadcrumb") => ComponentDef {
            render: breadcrumb::render,
            a11y_role: Some("navigation"),
            has_icon: false,
        },
        ("src/components/part03/WorkspaceBreadcrumb.tsx", "WorkspaceBreadcrumbItem") => ComponentDef {
            render: breadcrumb::render_item,
            a11y_role: Some("listitem"),
            has_icon: false,
        },
        ("src/components/part03/WorkspaceBreadcrumb.tsx", "WorkspaceBreadcrumbText") => ComponentDef {
            render: breadcrumb::render_text,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part03/WorkspaceBreadcrumb.tsx", "WorkspaceBreadcrumbSeparator") => {
            ComponentDef {
                render: breadcrumb::render_separator,
                a11y_role: None,
                has_icon: false,
            }
        }
        ("src/components/part04/agentIdentityIcon.tsx", "AgentIdentityIcon") => ComponentDef {
            render: agent_status::render_identity,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/part01/AgentStatusBadge.tsx", "AgentStatusBadge") => ComponentDef {
            render: agent_status::render_badge,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — shell chrome surfaces (story fixtures).
        ("src/shell/part02/TabStrip.tsx", "TabStripFixture") => ComponentDef {
            render: tab_strip::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — goto picker fixture (ui.goto-picker).
        ("src/shell/part01/GotoDialog.tsx", "GotoDialogFixture") => ComponentDef {
            render: goto_picker::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/part01/GotoDialog.tsx", "GotoBody") => ComponentDef {
            render: goto_picker::render_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/shell/part01/GotoDialog.tsx", "GotoRowBody") => ComponentDef {
            render: goto_picker::render_row_body,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/part01/GotoDialog.tsx", "GotoGlyph") => ComponentDef {
            render: goto_picker::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/part01/GotoDialog.tsx", "GotoFooterHint") => ComponentDef {
            render: goto_picker::render_footer_hint,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — command palette fixture (ui.command-palette).
        ("src/shell/part01/CommandMenu.tsx", "CommandMenuFixture") => ComponentDef {
            render: command_menu::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/part01/CommandMenu.tsx", "PaletteBody") => ComponentDef {
            render: command_menu::render_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/shell/part01/CommandMenu.tsx", "PaletteItemBody") => ComponentDef {
            render: command_menu::render_item_body,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/part01/CommandMenu.tsx", "PaletteGlyph") => ComponentDef {
            render: command_menu::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/part01/CommandMenu.tsx", "PaletteFooterHint") => ComponentDef {
            render: command_menu::render_footer_hint,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — notice toasts fixture (attention.notices).
        ("src/shell/part01/NoticeToasts.tsx", "NoticesFixture") => ComponentDef {
            render: notice_toasts::render_notices_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — workspace canvas fixture (ui.panegrid).
        ("src/shell/part02/WorkspaceCanvas.tsx", "PaneGridFixture") => ComponentDef {
            render: pane_grid::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/part02/WorkspaceCanvas.tsx", "PaneGridActionGlyph") => ComponentDef {
            render: pane_grid::render_action_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — machines plugin surface fixture (machines.surface).
        ("src/components/part02/MachinesSurface.tsx", "MachinesSurfaceFixture") => ComponentDef {
            render: machines_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — workspace sidebar fixture (ui.sidebar).
        ("src/shell/part02/WorkspaceSidebar.tsx", "SidebarFixture") => ComponentDef {
            render: workspace_sidebar::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — mcp plugin surface fixture (mcp.surface).
        ("src/components/part02/McpSurface.tsx", "McpSurfaceFixture") => ComponentDef {
            render: mcp_surface::render_fixture,
            a11y_role: None,
            has_icon: false,
        },
        // issue #937 — product dialogs (static prop-driven render).
        ("src/components/part03/RenameDialog.tsx", "RenameDialog")
        | ("src/components/part03/RenameDialog.tsx", "RenameDialogFixture") => ComponentDef {
            render: dialogs::render_rename,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part02/MachineDialog.tsx", "MachineDialog")
        | ("src/components/part02/MachineDialog.tsx", "MachineDialogFixture") => ComponentDef {
            render: dialogs::render_machine,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part02/PaneDetailsDialog.tsx", "PaneDetailsDialog")
        | ("src/components/part02/PaneDetailsDialog.tsx", "PaneDetailsDialogFixture") => ComponentDef {
            render: dialogs::render_details,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part02/PaneDetailsDialog.tsx", "Field") => ComponentDef {
            render: dialogs::render_field,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part02/PaneDetailsDialog.tsx", "DetailsSection") => ComponentDef {
            render: dialogs::render_details_section,
            a11y_role: None,
            has_icon: false,
        },

        ("src/components/part02/PaneMessageDialog.tsx", "PaneMessageDialog")
        | ("src/components/part02/PaneMessageDialog.tsx", "PaneMessageDialogFixture") => ComponentDef {
            render: dialogs::render_message,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part02/PaneDuplicateDialog.tsx", "PaneCopyDialog")
        | ("src/components/part02/PaneDuplicateDialog.tsx", "PaneCopyDialogFixture") => ComponentDef {
            render: dialogs::render_copy,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part02/PaneDuplicateDialog.tsx", "CopyDialogBody") => ComponentDef {
            render: dialogs::render_copy_body,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — shell chrome rows (static prop-driven render).
        ("src/shell/part02/WorkspaceRow.tsx", "WorkspaceRow") => ComponentDef {
            render: shell_rows::render_workspace_row,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/part01/AgentRow.tsx", "AgentRow") => ComponentDef {
            render: shell_rows::render_agent_row,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/part01/AgentHoverCard.tsx", "AgentHoverCard") => ComponentDef {
            render: shell_rows::render_agent_hover_card,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/part01/GotoDialog.tsx", "GotoDialog") => ComponentDef {
            render: goto_dialog::render,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/part01/CommandMenu.tsx", "CommandMenu") => ComponentDef {
            render: command_menu::render,
            a11y_role: None,
            has_icon: true,
        },
        // `settings_modal::render` was retired by the #939 settings
        // port; the base export resolves through the fixture renderer
        // with default props (general section), matching the story.
        ("src/shell/part02/SettingsModal.tsx", "SettingsModal") => ComponentDef {
            render: settings_modal::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — usage surface fixture (usage.surface).
        ("src/components/part03/UsageSurface.tsx", "UsageSurfaceFixture") => ComponentDef {
            render: usage_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/part03/UsageSurface.tsx", "UsageGlyph") => ComponentDef {
            render: usage_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/part03/UsageSurface.tsx", "QuotaBody") => ComponentDef {
            render: usage_surface::render_quota_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part03/UsageSurface.tsx", "QuotaProviderCard") => ComponentDef {
            render: usage_surface::render_provider_card,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part03/UsageSurface.tsx", "QuotaHubCard") => ComponentDef {
            render: usage_surface::render_hub_card,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part03/UsageSurface.tsx", "UsageBody") => ComponentDef {
            render: usage_surface::render_usage_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part03/UsageSurface.tsx", "CacheTokenRow") => ComponentDef {
            render: usage_surface::render_cache_token_row,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part03/UsageSurface.tsx", "TotalsGrid") => ComponentDef {
            render: usage_surface::render_totals_grid,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part03/UsageSurface.tsx", "CostBody") => ComponentDef {
            render: usage_surface::render_cost_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part03/UsageSurface.tsx", "CostTotals") => ComponentDef {
            render: usage_surface::render_cost_totals,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part03/UsageSurface.tsx", "DivergenceBody") => ComponentDef {
            render: usage_surface::render_divergence_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part03/UsageSurface.tsx", "DivergenceRow") => ComponentDef {
            render: usage_surface::render_divergence_row,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — automations plugin surface fixture
        // (automations.surface).
        ("src/components/part01/AutomationsSurface.tsx", "AutomationsSurfaceFixture") => ComponentDef {
            render: automations_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/part01/AutomationsSurface.tsx", "AutomationsGlyph") => ComponentDef {
            render: automations_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — conversations plugin surface fixture
        // (conversations.surface).
        ("src/components/part01/ConversationsSurface.tsx", "ConversationsSurfaceFixture") => ComponentDef {
            render: conversations_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/part01/ConversationsSurface.tsx", "ConversationsGlyph") => ComponentDef {
            render: conversations_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — handoffs plugin surface fixture
        // (handoffs.surface).
        ("src/components/part01/HandoffsSurface.tsx", "HandoffsSurfaceFixture") => ComponentDef {
            render: handoffs_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/part01/HandoffsSurface.tsx", "HandoffsGlyph") => ComponentDef {
            render: handoffs_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/part01/HandoffsSurface.tsx", "MutationDialogBody") => ComponentDef {
            render: handoffs_surface::render_mutation_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — artifacts plugin surface fixture
        // (artifacts.surface).
        ("src/components/part01/ArtifactsSurface.tsx", "ArtifactsSurfaceFixture") => ComponentDef {
            render: artifacts_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/part01/ArtifactsSurface.tsx", "ArtifactsGlyph") => ComponentDef {
            render: artifacts_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/part01/ArtifactsSurface.tsx", "MutationDialogBody") => ComponentDef {
            render: artifacts_surface::render_mutation_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part01/ArtifactsSurface.tsx", "RegisterDialogBody") => ComponentDef {
            render: artifacts_surface::render_register_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part01/ArtifactsSurface.tsx", "GcDialogBody") => ComponentDef {
            render: artifacts_surface::render_gc_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — checkpoints plugin surface fixture
        // (checkpoints.surface).
        ("src/components/part01/CheckpointsSurface.tsx", "CheckpointsSurfaceFixture") => ComponentDef {
            render: checkpoints_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — controls plugin surface fixture
        // (controls.surface).
        ("src/components/part01/ControlsSurface.tsx", "ControlsSurfaceFixture") => ComponentDef {
            render: controls_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/part01/ControlsSurface.tsx", "ControlsGlyph") => ComponentDef {
            render: controls_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/part01/ControlsSurface.tsx", "CommandDialogBody") => ComponentDef {
            render: controls_surface::render_command_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part01/ControlsSurface.tsx", "InterruptDialogBody") => ComponentDef {
            render: controls_surface::render_interrupt_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part01/ControlsSurface.tsx", "WaitDialogBody") => ComponentDef {
            render: controls_surface::render_wait_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/part01/ControlsSurface.tsx", "StartDialogBody") => ComponentDef {
            render: controls_surface::render_start_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — textgen plugin surface fixture
        // (textgen.surface).
        ("src/components/part03/TextGenSurface.tsx", "TextGenSurfaceFixture") => ComponentDef {
            render: textgen_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/part03/TextGenSurface.tsx", "TextGenGlyph") => ComponentDef {
            render: textgen_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — projects scripts surface fixture
        // (projects.scripts).
        ("src/components/part02/ProjectScriptsSurface.tsx", "ProjectScriptsSurfaceFixture") => ComponentDef {
            render: project_scripts_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/part02/ProjectScriptsSurface.tsx", "ProjectScriptsGlyph") => ComponentDef {
            render: project_scripts_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — sessions plugin surface fixture
        // (sessions.surface; contract herdr-plugins.session/v1).
        ("src/components/part03/SessionsSurface.tsx", "SessionsSurfaceFixture") => ComponentDef {
            render: sessions_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/part03/SessionsSurface.tsx", "SessionDialogBody") => ComponentDef {
            render: sessions_surface::render_session_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — projects registry surface fixture
        // (projects.registry).
        ("src/components/part02/ProjectsSurface.tsx", "ProjectsSurfaceFixture") => ComponentDef {
            render: projects_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — legacy `surfaces.projects` seeded-fixture
        // envelope (capability/list.generatedAt props) adapted onto
        // the registry renderer.
        ("src/components/part02/ProjectsSurface.tsx", "ProjectsSurfaceStoryFixture") => ComponentDef {
            render: projects_surface::render_story_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/part02/ProjectsSurface.tsx", "ProjectsGlyph") => ComponentDef {
            render: projects_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — secrets plugin surface fixture
        // (secrets.surface).
        ("src/components/part03/SecretsSurface.tsx", "SecretsSurfaceFixture") => ComponentDef {
            render: secrets_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/part03/SecretsSurface.tsx", "SecretsGlyph") => ComponentDef {
            render: secrets_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — settings modal fixture (settings.general /
        // settings.terminal / settings.launch-login).
        ("src/shell/part02/SettingsModal.tsx", "SettingsModalFixture") => ComponentDef {
            render: settings_modal::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/part02/SettingsModal.tsx", "SettingsGlyph") => ComponentDef {
            render: settings_modal::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — git surface fixture.
        ("src/components/part01/GitSurface.tsx", "GitSurfaceFixture") => ComponentDef {
            render: git_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        _ => return None,
    };
    Some(def)
}

#[path = "part01/agent_status.rs"]
pub mod agent_status;
#[path = "surface/part01/artifacts.rs"]
pub mod artifacts_surface;
#[path = "part01/alert.rs"]
pub mod alert;
#[path = "surface/part01/automations.rs"]
pub mod automations_surface;
#[path = "part01/autocomplete.rs"]
pub mod autocomplete;
#[path = "part01/badge.rs"]
pub mod badge;
#[path = "part01/breadcrumb.rs"]
pub mod breadcrumb;
#[path = "part01/button.rs"]
pub mod button;
#[path = "surface/part01/checkpoints.rs"]
pub mod checkpoints_surface;
#[path = "part01/collapsible.rs"]
pub mod collapsible;
#[path = "part01/command.rs"]
pub mod command;
#[path = "part01/command_menu.rs"]
pub mod command_menu;
#[path = "surface/part01/controls.rs"]
pub mod controls_surface;
#[path = "surface/part01/conversations.rs"]
pub mod conversations_surface;
#[path = "part02/dialog.rs"]
pub mod dialog;
#[path = "part02/dialogs.rs"]
pub mod dialogs;
#[path = "part02/empty.rs"]
pub mod empty;
#[path = "goto/dialog.rs"]
pub mod goto_dialog;
#[path = "goto/picker.rs"]
pub mod goto_picker;
#[path = "surface/part01/git.rs"]
pub mod git_surface;
#[path = "surface/part01/handoffs.rs"]
pub mod handoffs_surface;
#[path = "part02/input.rs"]
pub mod input;
#[path = "part02/kbd.rs"]
pub mod kbd;
#[path = "surface/part02/machines.rs"]
pub mod machines_surface;
#[path = "surface/part02/mcp.rs"]
pub mod mcp_surface;
#[path = "part02/menu.rs"]
pub mod menu;
#[path = "part02/middle_truncate.rs"]
pub mod middle_truncate;
#[path = "part02/notice_toasts.rs"]
pub mod notice_toasts;
#[path = "part03/overlay.rs"]
pub mod overlay;
#[path = "part03/pane_grid.rs"]
pub mod pane_grid;
#[path = "part03/popover.rs"]
pub mod popover;
#[path = "part03/project_scripts_surface.rs"]
pub mod project_scripts_surface;
#[path = "surface/part02/projects.rs"]
pub mod projects_surface;
#[path = "part03/refresh_icon.rs"]
pub mod refresh_icon;
#[path = "part03/scroll_area.rs"]
pub mod scroll_area;
#[path = "surface/part02/secrets.rs"]
pub mod secrets_surface;
#[path = "part03/select.rs"]
pub mod select;
#[path = "part03/separator.rs"]
pub mod separator;
#[path = "surface/part02/sessions.rs"]
pub mod sessions_surface;
#[path = "part03/settings_modal.rs"]
pub mod settings_modal;
#[path = "part04/sheet.rs"]
pub mod sheet;
#[path = "part04/shell_rows.rs"]
pub mod shell_rows;
#[path = "part04/show_more.rs"]
pub mod show_more;
#[path = "part04/sidebar.rs"]
pub mod sidebar;
#[path = "part04/skeleton.rs"]
pub mod skeleton;
#[path = "part04/spinner.rs"]
pub mod spinner;
#[path = "part04/surface.rs"]
pub mod surface;
#[path = "part04/switch.rs"]
pub mod switch;
#[path = "part04/tab_strip.rs"]
pub mod tab_strip;
#[path = "surface/part02/textgen.rs"]
pub mod textgen_surface;
#[path = "part05/theme_tiles.rs"]
pub mod theme_tiles;
#[path = "part05/toast.rs"]
pub mod toast;
#[path = "part05/toggle.rs"]
pub mod toggle;
#[path = "part05/tooltip.rs"]
pub mod tooltip;
#[path = "surface/part02/usage.rs"]
pub mod usage_surface;
#[path = "part05/workspace_sidebar.rs"]
pub mod workspace_sidebar;
