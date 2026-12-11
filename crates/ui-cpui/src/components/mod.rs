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

/// Ambient-animation frame interval (issue #1180). Decorative
/// animation — working arcs, spinners, skeleton pulses, toast
/// progress — must not hold the display link at refresh rate: every
/// CPUI frame repaints the whole window (the grain tile blend plus
/// the terminal's `render_full`), so a vsync-driven ambient repaint
/// saturates the UI thread and starves the bridge until the app
/// reads as frozen. [`ambient_repaint`] schedules one frame at this
/// cadence through the view's wake timer instead of `animating`.
pub const AMBIENT_FRAME_INTERVAL: std::time::Duration =
    std::time::Duration::from_millis(33);

/// Request the next ambient-animation frame without vsync pacing.
/// Call on every frame the animation should continue; the wake timer
/// re-arms ~33 ms out, so decorative motion stays alive at ~30 fps
/// while event-driven repaints remain unaffected.
pub fn ambient_repaint(ui: &mut Ui<'_>) {
    ui.request_repaint_after(AMBIENT_FRAME_INTERVAL);
}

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
        ("src/components/ui/actions/button.tsx", "Button") => ComponentDef {
            render: button::render,
            a11y_role: Some("button"),
            has_icon: false,
        },
        ("src/components/ui/feedback/alert.tsx", "Alert") => ComponentDef {
            render: alert::render_alert,
            a11y_role: Some("alert"),
            has_icon: false,
        },
        ("src/components/ui/feedback/alert.tsx", "AlertTitle")
        | ("src/components/ui/feedback/alert.tsx", "AlertDescription")
        | ("src/components/ui/feedback/alert.tsx", "AlertAction") => ComponentDef {
            render: alert::render_slot,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/fields/input.tsx", "Input") => ComponentDef {
            render: input::render,
            a11y_role: Some("textbox"),
            has_icon: false,
        },
        // The Web `Textarea` maps to the input port (`rows`/resize are
        // recorded diffs — same convention as `dialogs.rs`); its
        // accessible name falls back to `textContent` (the value),
        // unlike `<input>`'s `placeholder` fallback.
        ("src/components/ui/fields/input.tsx", "Textarea") => ComponentDef {
            render: input::render_textarea,
            a11y_role: Some("textbox"),
            has_icon: false,
        },
        ("src/components/ui/feedback/spinner.tsx", "Spinner") => ComponentDef {
            render: spinner::render,
            a11y_role: Some("status"),
            has_icon: true,
        },
        ("src/components/plugins/surfaceLayout.tsx", "SurfaceLoadingRows") => ComponentDef {
            render: surface::render_loading_rows,
            a11y_role: Some("status"),
            has_icon: false,
        },
        ("src/components/plugins/surfaceLayout.tsx", "SurfaceSkeletonRows") => ComponentDef {
            render: surface::render_skeleton_rows,
            a11y_role: Some("status"),
            has_icon: false,
        },
        // issue #937 — remaining surfaceLayout variants.
        ("src/components/plugins/surfaceLayout.tsx", "SurfacePanelHeader") => ComponentDef {
            render: surface::render_panel_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/surfaceLayout.tsx", "SurfaceSection") => ComponentDef {
            render: surface::render_section,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/surfaceLayout.tsx", "SurfaceDetailsSection") => ComponentDef {
            render: surface::render_details_section,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/surfaceLayout.tsx", "SurfaceGroupHeader") => ComponentDef {
            render: surface::render_group_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/surfaceLayout.tsx", "SurfaceGroup") => ComponentDef {
            render: surface::render_group,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/surfaceLayout.tsx", "SurfaceRow") => ComponentDef {
            render: surface::render_row,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/surfaceLayout.tsx", "SurfaceLoadingRow") => ComponentDef {
            render: surface::render_loading_row,
            a11y_role: Some("status"),
            has_icon: false,
        },
        ("src/components/plugins/surfaceLayout.tsx", "SurfaceNote") => ComponentDef {
            render: surface::render_note,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/surfaceLayout.tsx", "SurfaceEmpty") => ComponentDef {
            render: surface::render_surface_empty,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/surfaceLayout.tsx", "MutationFeedback") => ComponentDef {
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
        ("src/components/agent/providerIcon.tsx", "AgentProviderIcon") => ComponentDef {
            render: agent_status::render_provider_icon,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/ui/feedback/badge.tsx", "Badge") => ComponentDef {
            render: badge::render,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/feedback/status-badge.tsx", "StatusBadge") => ComponentDef {
            render: badge::render_status,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/fields/kbd.tsx", "Kbd") => ComponentDef {
            render: kbd::render,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/fields/kbd.tsx", "KbdGroup") => ComponentDef {
            render: kbd::render_group,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/layout/separator.tsx", "Separator") => ComponentDef {
            render: separator::render,
            a11y_role: Some("separator"),
            has_icon: false,
        },
        ("src/components/ui/feedback/skeleton.tsx", "Skeleton") => ComponentDef {
            render: skeleton::render,
            a11y_role: None,
            has_icon: false,
        },
        // issue #931 — overlay/form primitives.
        ("src/components/ui/overlays/dialog.tsx", "Dialog")
        | ("src/components/ui/overlays/dialog.tsx", "DialogPortal")
        | ("src/components/ui/overlays/dialog.tsx", "DialogViewport")
        | ("src/components/ui/overlays/dialog.tsx", "DialogTrigger")
        | ("src/components/ui/overlays/dialog.tsx", "DialogClose") => ComponentDef {
            render: dialog::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/dialog.tsx", "DialogPopup")
        | ("src/components/ui/overlays/dialog.tsx", "DialogContent") => ComponentDef {
            render: dialog::render_popup,
            a11y_role: Some("dialog"),
            has_icon: true, // close glyph
        },
        ("src/components/ui/overlays/dialog.tsx", "DialogHeader") => ComponentDef {
            render: dialog::render_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/dialog.tsx", "DialogFooter") => ComponentDef {
            render: dialog::render_footer,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/dialog.tsx", "DialogTitle") => ComponentDef {
            render: dialog::render_title,
            a11y_role: Some("heading"),
            has_icon: false,
        },
        ("src/components/ui/overlays/dialog.tsx", "DialogDescription") => ComponentDef {
            render: dialog::render_description,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/dialog.tsx", "DialogPanel") => ComponentDef {
            render: dialog::render_panel,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/dialog.tsx", "DialogAction") => ComponentDef {
            render: dialog::render_action,
            a11y_role: Some("button"),
            has_icon: false,
        },
        ("src/components/ui/overlays/popover.tsx", "Popover")
        | ("src/components/ui/overlays/popover.tsx", "PopoverTrigger")
        | ("src/components/ui/overlays/popover.tsx", "PopoverClose") => ComponentDef {
            render: popover::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/popover.tsx", "PopoverPopup")
        | ("src/components/ui/overlays/popover.tsx", "PopoverContent") => ComponentDef {
            render: popover::render_popup,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/popover.tsx", "PopoverTitle") => ComponentDef {
            render: popover::render_title,
            a11y_role: Some("heading"),
            has_icon: false,
        },
        ("src/components/ui/overlays/tooltip.tsx", "Tooltip")
        | ("src/components/ui/overlays/tooltip.tsx", "TooltipTrigger")
        | ("src/components/ui/overlays/tooltip.tsx", "TooltipScrollDismissArea") => ComponentDef {
            render: tooltip::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/tooltip.tsx", "TooltipPopup") => ComponentDef {
            render: tooltip::render_popup,
            a11y_role: Some("tooltip"),
            has_icon: false,
        },
        ("src/components/ui/overlays/sheet.tsx", "Sheet")
        | ("src/components/ui/overlays/sheet.tsx", "SheetPortal")
        | ("src/components/ui/overlays/sheet.tsx", "SheetBackdrop")
        | ("src/components/ui/overlays/sheet.tsx", "SheetOverlay")
        | ("src/components/ui/overlays/sheet.tsx", "SheetViewport") => ComponentDef {
            render: sheet::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/sheet.tsx", "SheetPopup")
        | ("src/components/ui/overlays/sheet.tsx", "SheetContent") => ComponentDef {
            render: sheet::render_popup,
            a11y_role: Some("dialog"),
            has_icon: true, // close glyph
        },
        ("src/components/ui/overlays/sheet.tsx", "SheetHeader") => ComponentDef {
            render: sheet::render_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/sheet.tsx", "SheetTitle") => ComponentDef {
            render: sheet::render_title,
            a11y_role: Some("heading"),
            has_icon: false,
        },
        ("src/components/ui/overlays/sheet.tsx", "SheetDescription") => ComponentDef {
            render: sheet::render_description,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/menu.tsx", "Menu")
        | ("src/components/ui/overlays/menu.tsx", "DropdownMenu")
        | ("src/components/ui/overlays/menu.tsx", "MenuTrigger")
        | ("src/components/ui/overlays/menu.tsx", "DropdownMenuTrigger")
        | ("src/components/ui/overlays/menu.tsx", "DropdownMenuGroup")
        | ("src/components/ui/overlays/menu.tsx", "MenuSub")
        | ("src/components/ui/overlays/menu.tsx", "DropdownMenuSub")
        | ("src/components/ui/overlays/menu.tsx", "MenuSearchInput") => ComponentDef {
            render: menu::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/menu.tsx", "MenuGroup") => ComponentDef {
            render: menu::render_group,
            a11y_role: Some("group"),
            has_icon: false,
        },
        ("src/components/ui/overlays/menu.tsx", "MenuPopup")
        | ("src/components/ui/overlays/menu.tsx", "DropdownMenuContent") => ComponentDef {
            render: menu::render_popup,
            a11y_role: Some("menu"),
            has_icon: false,
        },
        ("src/components/ui/overlays/menu.tsx", "MenuSubPopup")
        | ("src/components/ui/overlays/menu.tsx", "DropdownMenuSubContent") => ComponentDef {
            render: menu::render_sub_popup,
            a11y_role: Some("menu"),
            has_icon: false,
        },
        ("src/components/ui/overlays/menu.tsx", "MenuItem")
        | ("src/components/ui/overlays/menu.tsx", "DropdownMenuItem") => ComponentDef {
            render: menu::render_item,
            a11y_role: Some("menuitem"),
            has_icon: false,
        },
        ("src/components/ui/overlays/menu.tsx", "MenuItemLabel") => ComponentDef {
            render: menu::render_item_label,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/menu.tsx", "MenuSubTrigger")
        | ("src/components/ui/overlays/menu.tsx", "DropdownMenuSubTrigger") => ComponentDef {
            render: menu::render_sub_trigger,
            a11y_role: Some("menuitem"),
            has_icon: true, // chevron glyph
        },
        ("src/components/ui/overlays/menu.tsx", "MenuCheckboxItem")
        | ("src/components/ui/overlays/menu.tsx", "DropdownMenuCheckboxItem") => ComponentDef {
            render: menu::render_checkbox_item,
            a11y_role: Some("menuitemcheckbox"),
            has_icon: false,
        },
        ("src/components/ui/overlays/menu.tsx", "MenuRadioGroup") => ComponentDef {
            render: menu::render_radio_group,
            a11y_role: Some("group"),
            has_icon: false,
        },
        ("src/components/ui/overlays/menu.tsx", "DropdownMenuRadioGroup") => ComponentDef {
            render: menu::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/menu.tsx", "MenuRadioItem")
        | ("src/components/ui/overlays/menu.tsx", "DropdownMenuRadioItem") => ComponentDef {
            render: menu::render_radio_item,
            a11y_role: Some("menuitemradio"),
            has_icon: false,
        },
        ("src/components/ui/overlays/menu.tsx", "MenuRadioItemIndicator") => ComponentDef {
            render: menu::render_radio_indicator,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/ui/overlays/menu.tsx", "MenuGroupLabel")
        | ("src/components/ui/overlays/menu.tsx", "DropdownMenuLabel") => ComponentDef {
            render: menu::render_group_label,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/menu.tsx", "MenuSeparator")
        | ("src/components/ui/overlays/menu.tsx", "DropdownMenuSeparator") => ComponentDef {
            render: menu::render_separator,
            a11y_role: Some("separator"),
            has_icon: false,
        },
        ("src/components/ui/overlays/menu.tsx", "MenuShortcut")
        | ("src/components/ui/overlays/menu.tsx", "DropdownMenuShortcut") => ComponentDef {
            render: menu::render_shortcut,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/menu.tsx", "MenuItemDetail") => ComponentDef {
            render: menu::render_item_detail,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/context-menu.tsx", "ContextMenu")
        | ("src/components/ui/overlays/context-menu.tsx", "ContextMenuSub") => ComponentDef {
            render: menu::render_context_root,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/context-menu.tsx", "ContextMenuTrigger") => ComponentDef {
            render: menu::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/context-menu.tsx", "ContextMenuContent")
        | ("src/components/ui/overlays/context-menu.tsx", "ContextMenuSubPopup") => ComponentDef {
            render: menu::render_context_content,
            a11y_role: Some("menu"),
            has_icon: false,
        },
        ("src/components/ui/overlays/context-menu.tsx", "ContextMenuItem") => ComponentDef {
            render: menu::render_context_item,
            a11y_role: Some("menuitem"),
            has_icon: false,
        },
        ("src/components/ui/overlays/context-menu.tsx", "ContextMenuSeparator") => ComponentDef {
            render: menu::render_context_separator,
            a11y_role: Some("separator"),
            has_icon: false,
        },
        ("src/components/ui/overlays/context-menu.tsx", "ContextMenuSubTrigger") => ComponentDef {
            render: menu::render_context_sub_trigger,
            a11y_role: Some("menuitem"),
            has_icon: true,
        },
        ("src/components/ui/fields/select.tsx", "Select") => ComponentDef {
            render: select::render_root,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/fields/select.tsx", "SelectTrigger") => ComponentDef {
            render: select::render_trigger,
            a11y_role: Some("combobox"),
            has_icon: true, // chevron glyph
        },
        ("src/components/ui/fields/select.tsx", "SelectValue") => ComponentDef {
            render: select::render_value,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/fields/select.tsx", "SelectContent") => ComponentDef {
            render: select::render_content,
            a11y_role: Some("listbox"),
            has_icon: false,
        },
        ("src/components/ui/fields/select.tsx", "SelectItem") => ComponentDef {
            render: select::render_item,
            a11y_role: Some("option"),
            has_icon: true, // check glyph when selected
        },
        ("src/components/ui/fields/autocomplete.tsx", "Autocomplete") => ComponentDef {
            render: autocomplete::render_root,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/fields/autocomplete.tsx", "AutocompleteInput") => ComponentDef {
            render: autocomplete::render_input,
            a11y_role: Some("combobox"),
            has_icon: false,
        },
        ("src/components/ui/fields/autocomplete.tsx", "AutocompletePopup") => ComponentDef {
            render: autocomplete::render_popup,
            a11y_role: Some("listbox"),
            has_icon: false,
        },
        ("src/components/ui/fields/autocomplete.tsx", "AutocompleteItem") => ComponentDef {
            render: autocomplete::render_item,
            a11y_role: Some("option"),
            has_icon: false,
        },
        ("src/components/ui/fields/autocomplete.tsx", "AutocompleteGroup") => ComponentDef {
            render: autocomplete::render_group,
            a11y_role: Some("group"),
            has_icon: false,
        },
        ("src/components/ui/fields/autocomplete.tsx", "AutocompleteCollection")
        | ("src/components/ui/fields/autocomplete.tsx", "AutocompleteTrigger")
        | ("src/components/ui/fields/autocomplete.tsx", "AutocompleteListVirtualized") => ComponentDef {
            render: autocomplete::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/fields/autocomplete.tsx", "AutocompleteGroupLabel")
        | ("src/components/ui/fields/autocomplete.tsx", "AutocompleteListHeading") => ComponentDef {
            render: autocomplete::render_group_label,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/fields/autocomplete.tsx", "AutocompleteEmpty") => ComponentDef {
            render: autocomplete::render_empty,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/fields/autocomplete.tsx", "AutocompleteList") => ComponentDef {
            render: autocomplete::render_list,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/fields/autocomplete.tsx", "AutocompleteClear") => ComponentDef {
            render: autocomplete::render_clear,
            a11y_role: Some("button"),
            has_icon: true,
        },
        ("src/components/ui/overlays/command.tsx", "CommandDialog")
        | ("src/components/ui/overlays/command.tsx", "CommandDialogTrigger")
        | ("src/components/ui/overlays/command.tsx", "CommandDialogBackdrop")
        | ("src/components/ui/overlays/command.tsx", "CommandDialogViewport")
        | ("src/components/ui/overlays/command.tsx", "Command")
        | ("src/components/ui/overlays/command.tsx", "CommandPanel")
        | ("src/components/ui/overlays/command.tsx", "CommandCollection")
        | ("src/components/ui/overlays/command.tsx", "CommandListVirtualized") => ComponentDef {
            render: command::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/command.tsx", "CommandGroup") => ComponentDef {
            render: command::render_group,
            a11y_role: Some("group"),
            has_icon: false,
        },
        ("src/components/ui/overlays/command.tsx", "CommandDialogPopup") => ComponentDef {
            render: command::render_dialog_popup,
            a11y_role: Some("dialog"),
            has_icon: false,
        },
        ("src/components/ui/overlays/command.tsx", "CommandInput") => ComponentDef {
            render: command::render_input,
            a11y_role: Some("textbox"),
            has_icon: true, // search glyph
        },
        ("src/components/ui/overlays/command.tsx", "CommandList") => ComponentDef {
            render: command::render_list,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/command.tsx", "CommandListHeading")
        | ("src/components/ui/overlays/command.tsx", "CommandGroupLabel") => ComponentDef {
            render: command::render_group_label,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/command.tsx", "CommandItem") => ComponentDef {
            render: command::render_item,
            a11y_role: Some("option"),
            has_icon: false,
        },
        ("src/components/ui/overlays/command.tsx", "CommandShortcut") => ComponentDef {
            render: command::render_shortcut,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/command.tsx", "CommandFooter") => ComponentDef {
            render: command::render_footer,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/overlays/command.tsx", "CommandFooterAction") => ComponentDef {
            render: command::render_footer_action,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/actions/switch.tsx", "Switch") => ComponentDef {
            render: switch::render_switch,
            a11y_role: Some("switch"),
            has_icon: false,
        },
        ("src/components/ui/actions/toggle.tsx", "Toggle") => ComponentDef {
            render: toggle::render_toggle,
            a11y_role: Some("button"),
            has_icon: false,
        },
        ("src/components/ui/actions/toggle-group.tsx", "ToggleGroup") => ComponentDef {
            render: toggle::render_toggle_group,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/actions/toggle-group.tsx", "Toggle")
        | ("src/components/ui/actions/toggle-group.tsx", "ToggleGroupItem") => ComponentDef {
            render: toggle::render_toggle_group_item,
            a11y_role: Some("button"),
            has_icon: false,
        },
        ("src/components/ui/actions/show_more_button.tsx", "ShowMoreButton") => ComponentDef {
            render: show_more::render_show_more,
            a11y_role: Some("button"),
            has_icon: true,
        },
        ("src/components/ui/actions/refresh-icon.tsx", "RefreshIcon") => ComponentDef {
            render: refresh_icon::render_refresh_icon,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/ui/layout/collapsible_section_header.tsx", "CollapsibleSectionHeader") => {
            ComponentDef {
                render: collapsible::render_collapsible_header,
                a11y_role: Some("button"),
                has_icon: true,
            }
        }
        ("src/components/ui/feedback/empty.tsx", "Empty") => ComponentDef {
            render: empty::render_empty,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/feedback/empty.tsx", "EmptyHeader") => ComponentDef {
            render: empty::render_empty_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/feedback/empty.tsx", "EmptyMedia") => ComponentDef {
            render: empty::render_empty_media,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/feedback/empty.tsx", "EmptyTitle") => ComponentDef {
            render: empty::render_empty_title,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/feedback/empty.tsx", "EmptyDescription") => ComponentDef {
            render: empty::render_empty_description,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/feedback/empty.tsx", "EmptyContent") => ComponentDef {
            render: empty::render_empty_content,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/layout/scroll-area.tsx", "ScrollArea") => ComponentDef {
            render: scroll_area::render_scroll_area,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/layout/scroll-area.tsx", "ScrollBar") => ComponentDef {
            render: scroll_area::render_scroll_bar,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/layout/middle-truncate.tsx", "MiddleTruncate") => ComponentDef {
            render: middle_truncate::render_middle_truncate,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/feedback/toast.tsx", "ToastFixture") => ComponentDef {
            render: toast::render_toast_fixture,
            a11y_role: None,
            has_icon: true, // type icon + dismiss glyph
        },
        ("src/components/ui/feedback/toast.tsx", "ToastProvider") => ComponentDef {
            render: toast::render_passthrough,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/layout/sidebar.tsx", "SidebarProvider") => ComponentDef {
            render: sidebar::render_sidebar_provider,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/layout/sidebar.tsx", "Sidebar") => ComponentDef {
            render: sidebar::render_sidebar,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/layout/sidebar.tsx", "SidebarHeader") => ComponentDef {
            render: sidebar::render_sidebar_header,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/layout/sidebar.tsx", "SidebarFooter") => ComponentDef {
            render: sidebar::render_sidebar_footer,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/layout/sidebar.tsx", "SidebarContent") => ComponentDef {
            render: sidebar::render_sidebar_content,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/layout/sidebar.tsx", "SidebarGroup") => ComponentDef {
            render: sidebar::render_sidebar_group,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/layout/sidebar.tsx", "SidebarMenu") => ComponentDef {
            render: sidebar::render_sidebar_menu,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/layout/sidebar.tsx", "SidebarMenuItem") => ComponentDef {
            render: sidebar::render_sidebar_menu_item,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/layout/sidebar.tsx", "SidebarMenuSubItem") => ComponentDef {
            render: sidebar::render_sidebar_menu_sub_item,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/layout/sidebar.tsx", "SidebarMenuButton") => ComponentDef {
            render: sidebar::render_sidebar_menu_button,
            a11y_role: Some("button"),
            has_icon: false,
        },
        ("src/components/ui/layout/sidebar.tsx", "SidebarMenuSub") => ComponentDef {
            render: sidebar::render_sidebar_menu_sub,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/layout/sidebar.tsx", "SidebarMenuSubButton") => ComponentDef {
            render: sidebar::render_sidebar_menu_sub_button,
            a11y_role: Some("link"),
            has_icon: false,
        },
        ("src/components/ui/layout/sidebar.tsx", "SidebarInset") => ComponentDef {
            render: sidebar::render_sidebar_inset,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/ui/layout/sidebar.tsx", "SidebarInput") => ComponentDef {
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
        ("src/components/agent/identityIcon.tsx", "AgentIdentityIcon") => ComponentDef {
            render: agent_status::render_identity,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/agent/statusBadge.tsx", "AgentStatusBadge") => ComponentDef {
            render: agent_status::render_badge,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — shell chrome surfaces (story fixtures).
        ("src/shell/chrome/TabStrip.tsx", "TabStripFixture") => ComponentDef {
            render: tab_strip::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — goto picker fixture (ui.goto-picker).
        ("src/shell/overlays/GotoDialog.tsx", "GotoDialogFixture") => ComponentDef {
            render: goto_picker::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/overlays/GotoDialog.tsx", "GotoBody") => ComponentDef {
            render: goto_picker::render_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/shell/overlays/GotoDialog.tsx", "GotoRowBody") => ComponentDef {
            render: goto_picker::render_row_body,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/overlays/GotoDialog.tsx", "GotoGlyph") => ComponentDef {
            render: goto_picker::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/overlays/GotoDialog.tsx", "GotoFooterHint") => ComponentDef {
            render: goto_picker::render_footer_hint,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — command palette fixture (ui.command-palette).
        ("src/shell/overlays/CommandMenu.tsx", "CommandMenuFixture") => ComponentDef {
            render: command_menu::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/overlays/CommandMenu.tsx", "PaletteBody") => ComponentDef {
            render: command_menu::render_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/shell/overlays/CommandMenu.tsx", "PaletteItemBody") => ComponentDef {
            render: command_menu::render_item_body,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/overlays/CommandMenu.tsx", "PaletteGlyph") => ComponentDef {
            render: command_menu::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/overlays/CommandMenu.tsx", "PaletteFooterHint") => ComponentDef {
            render: command_menu::render_footer_hint,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — notice toasts fixture (attention.notices).
        ("src/shell/overlays/NoticeToasts.tsx", "NoticesFixture") => ComponentDef {
            render: notice_toasts::render_notices_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — workspace canvas fixture (ui.panegrid).
        ("src/shell/canvas/workspace.tsx", "PaneGridFixture") => ComponentDef {
            render: pane_grid::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/canvas/workspace.tsx", "PaneGridActionGlyph") => ComponentDef {
            render: pane_grid::render_action_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — machines plugin surface fixture (machines.surface).
        ("src/components/plugins/services/MachinesSurface.tsx", "MachinesSurfaceFixture") => ComponentDef {
            render: machines_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — workspace sidebar fixture (ui.sidebar).
        ("src/shell/chrome/WorkspaceSidebar.tsx", "SidebarFixture") => ComponentDef {
            render: workspace_sidebar::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — mcp plugin surface fixture (mcp.surface).
        ("src/components/plugins/services/McpSurface.tsx", "McpSurfaceFixture") => ComponentDef {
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
        ("src/components/dialogs/RenameDialog.tsx", "RenameDialog")
        | ("src/components/dialogs/RenameDialog.tsx", "RenameDialogFixture") => ComponentDef {
            render: dialogs::render_rename,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/dialogs/MachineDialog.tsx", "MachineDialog")
        | ("src/components/dialogs/MachineDialog.tsx", "MachineDialogFixture") => ComponentDef {
            render: dialogs::render_machine,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/dialogs/PaneDetailsDialog.tsx", "PaneDetailsDialog")
        | ("src/components/dialogs/PaneDetailsDialog.tsx", "PaneDetailsDialogFixture") => ComponentDef {
            render: dialogs::render_details,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/dialogs/PaneDetailsDialog.tsx", "Field") => ComponentDef {
            render: dialogs::render_field,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/dialogs/PaneDetailsDialog.tsx", "DetailsSection") => ComponentDef {
            render: dialogs::render_details_section,
            a11y_role: None,
            has_icon: false,
        },

        ("src/components/dialogs/PaneMessageDialog.tsx", "PaneMessageDialog")
        | ("src/components/dialogs/PaneMessageDialog.tsx", "PaneMessageDialogFixture") => ComponentDef {
            render: dialogs::render_message,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/dialogs/PaneDuplicateDialog.tsx", "PaneCopyDialog")
        | ("src/components/dialogs/PaneDuplicateDialog.tsx", "PaneCopyDialogFixture") => ComponentDef {
            render: dialogs::render_copy,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/dialogs/PaneDuplicateDialog.tsx", "CopyDialogBody") => ComponentDef {
            render: dialogs::render_copy_body,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — shell chrome rows (static prop-driven render).
        ("src/shell/chrome/WorkspaceRow.tsx", "WorkspaceRow") => ComponentDef {
            render: shell_rows::render_workspace_row,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/chrome/AgentRow.tsx", "AgentRow") => ComponentDef {
            render: shell_rows::render_agent_row,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/chrome/AgentHoverCard.tsx", "AgentHoverCard") => ComponentDef {
            render: shell_rows::render_agent_hover_card,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/overlays/GotoDialog.tsx", "GotoDialog") => ComponentDef {
            render: goto_dialog::render,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/overlays/CommandMenu.tsx", "CommandMenu") => ComponentDef {
            render: command_menu::render,
            a11y_role: None,
            has_icon: true,
        },
        // `settings_modal::render` was retired by the #939 settings
        // port; the base export resolves through the fixture renderer
        // with default props (general section), matching the story.
        ("src/shell/overlays/SettingsModal.tsx", "SettingsModal") => ComponentDef {
            render: settings_modal::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — usage surface fixture (usage.surface).
        ("src/components/plugins/services/UsageSurface.tsx", "UsageSurfaceFixture") => ComponentDef {
            render: usage_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/plugins/services/UsageSurface.tsx", "UsageGlyph") => ComponentDef {
            render: usage_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/plugins/services/UsageSurface.tsx", "QuotaBody") => ComponentDef {
            render: usage_surface::render_quota_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/services/UsageSurface.tsx", "QuotaProviderCard") => ComponentDef {
            render: usage_surface::render_provider_card,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/services/UsageSurface.tsx", "QuotaHubCard") => ComponentDef {
            render: usage_surface::render_hub_card,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/services/UsageSurface.tsx", "UsageBody") => ComponentDef {
            render: usage_surface::render_usage_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/services/UsageSurface.tsx", "CacheTokenRow") => ComponentDef {
            render: usage_surface::render_cache_token_row,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/services/UsageSurface.tsx", "TotalsGrid") => ComponentDef {
            render: usage_surface::render_totals_grid,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/services/UsageSurface.tsx", "CostBody") => ComponentDef {
            render: usage_surface::render_cost_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/services/UsageSurface.tsx", "CostTotals") => ComponentDef {
            render: usage_surface::render_cost_totals,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/services/UsageSurface.tsx", "DivergenceBody") => ComponentDef {
            render: usage_surface::render_divergence_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/services/UsageSurface.tsx", "DivergenceRow") => ComponentDef {
            render: usage_surface::render_divergence_row,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — automations plugin surface fixture
        // (automations.surface).
        ("src/components/plugins/agents/AutomationsSurface.tsx", "AutomationsSurfaceFixture") => ComponentDef {
            render: automations_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/plugins/agents/AutomationsSurface.tsx", "AutomationsGlyph") => ComponentDef {
            render: automations_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — conversations plugin surface fixture
        // (conversations.surface).
        ("src/components/plugins/agents/ConversationsSurface.tsx", "ConversationsSurfaceFixture") => ComponentDef {
            render: conversations_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/plugins/agents/ConversationsSurface.tsx", "ConversationsGlyph") => ComponentDef {
            render: conversations_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — handoffs plugin surface fixture
        // (handoffs.surface).
        ("src/components/plugins/agents/HandoffsSurface.tsx", "HandoffsSurfaceFixture") => ComponentDef {
            render: handoffs_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/plugins/agents/HandoffsSurface.tsx", "HandoffsGlyph") => ComponentDef {
            render: handoffs_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/plugins/agents/HandoffsSurface.tsx", "MutationDialogBody") => ComponentDef {
            render: handoffs_surface::render_mutation_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — artifacts plugin surface fixture
        // (artifacts.surface).
        ("src/components/plugins/agents/ArtifactsSurface.tsx", "ArtifactsSurfaceFixture") => ComponentDef {
            render: artifacts_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/plugins/agents/ArtifactsSurface.tsx", "ArtifactsGlyph") => ComponentDef {
            render: artifacts_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/plugins/agents/ArtifactsSurface.tsx", "MutationDialogBody") => ComponentDef {
            render: artifacts_surface::render_mutation_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/agents/ArtifactsSurface.tsx", "RegisterDialogBody") => ComponentDef {
            render: artifacts_surface::render_register_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/agents/ArtifactsSurface.tsx", "GcDialogBody") => ComponentDef {
            render: artifacts_surface::render_gc_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — checkpoints plugin surface fixture
        // (checkpoints.surface).
        ("src/components/plugins/agents/CheckpointsSurface.tsx", "CheckpointsSurfaceFixture") => ComponentDef {
            render: checkpoints_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — controls plugin surface fixture
        // (controls.surface).
        ("src/components/plugins/agents/ControlsSurface.tsx", "ControlsSurfaceFixture") => ComponentDef {
            render: controls_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/plugins/agents/ControlsSurface.tsx", "ControlsGlyph") => ComponentDef {
            render: controls_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/plugins/agents/ControlsSurface.tsx", "CommandDialogBody") => ComponentDef {
            render: controls_surface::render_command_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/agents/ControlsSurface.tsx", "InterruptDialogBody") => ComponentDef {
            render: controls_surface::render_interrupt_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/agents/ControlsSurface.tsx", "WaitDialogBody") => ComponentDef {
            render: controls_surface::render_wait_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        ("src/components/plugins/agents/ControlsSurface.tsx", "StartDialogBody") => ComponentDef {
            render: controls_surface::render_start_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — textgen plugin surface fixture
        // (textgen.surface).
        ("src/components/plugins/services/TextGenSurface.tsx", "TextGenSurfaceFixture") => ComponentDef {
            render: textgen_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/plugins/services/TextGenSurface.tsx", "TextGenGlyph") => ComponentDef {
            render: textgen_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — projects scripts surface fixture
        // (projects.scripts).
        ("src/components/plugins/code/ProjectScriptsSurface.tsx", "ProjectScriptsSurfaceFixture") => ComponentDef {
            render: project_scripts_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/plugins/code/ProjectScriptsSurface.tsx", "ProjectScriptsGlyph") => ComponentDef {
            render: project_scripts_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — sessions plugin surface fixture
        // (sessions.surface; contract herdr-plugins.session/v1).
        ("src/components/plugins/services/SessionsSurface.tsx", "SessionsSurfaceFixture") => ComponentDef {
            render: sessions_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/plugins/services/SessionsSurface.tsx", "SessionDialogBody") => ComponentDef {
            render: sessions_surface::render_session_dialog_body,
            a11y_role: None,
            has_icon: false,
        },
        // issue #939 — projects registry surface fixture
        // (projects.registry).
        ("src/components/plugins/code/ProjectsSurface.tsx", "ProjectsSurfaceFixture") => ComponentDef {
            render: projects_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — legacy `surfaces.projects` seeded-fixture
        // envelope (capability/list.generatedAt props) adapted onto
        // the registry renderer.
        ("src/components/plugins/code/ProjectsSurface.tsx", "ProjectsSurfaceStoryFixture") => ComponentDef {
            render: projects_surface::render_story_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/plugins/code/ProjectsSurface.tsx", "ProjectsGlyph") => ComponentDef {
            render: projects_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — secrets plugin surface fixture
        // (secrets.surface).
        ("src/components/plugins/services/SecretsSurface.tsx", "SecretsSurfaceFixture") => ComponentDef {
            render: secrets_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/components/plugins/services/SecretsSurface.tsx", "SecretsGlyph") => ComponentDef {
            render: secrets_surface::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — settings modal fixture (settings.general /
        // settings.terminal / settings.launch-login).
        ("src/shell/overlays/SettingsModal.tsx", "SettingsModalFixture") => ComponentDef {
            render: settings_modal::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        ("src/shell/overlays/SettingsModal.tsx", "SettingsGlyph") => ComponentDef {
            render: settings_modal::render_glyph,
            a11y_role: None,
            has_icon: true,
        },
        // issue #939 — git surface fixture.
        ("src/components/plugins/code/GitSurface.tsx", "GitSurfaceFixture") => ComponentDef {
            render: git_surface::render_fixture,
            a11y_role: None,
            has_icon: true,
        },
        _ => return None,
    };
    Some(def)
}

#[path = "feedback/agent_status.rs"]
pub mod agent_status;
#[path = "surfaces/activity/artifacts.rs"]
pub mod artifacts_surface;
#[path = "feedback/alert.rs"]
pub mod alert;
#[path = "surfaces/activity/automations.rs"]
pub mod automations_surface;
#[path = "fields/autocomplete.rs"]
pub mod autocomplete;
#[path = "feedback/badge.rs"]
pub mod badge;
#[path = "nav/breadcrumb.rs"]
pub mod breadcrumb;
#[path = "actions/button.rs"]
pub mod button;
#[path = "surfaces/activity/checkpoints.rs"]
pub mod checkpoints_surface;
#[path = "layout/collapsible.rs"]
pub mod collapsible;
#[path = "overlays/command.rs"]
pub mod command;
#[path = "overlays/command_menu.rs"]
pub mod command_menu;
#[path = "surfaces/agent/controls.rs"]
pub mod controls_surface;
#[path = "surfaces/agent/conversations.rs"]
pub mod conversations_surface;
#[path = "overlays/dialog.rs"]
pub mod dialog;
#[path = "overlays/dialogs.rs"]
pub mod dialogs;
#[path = "feedback/empty.rs"]
pub mod empty;
#[path = "goto/dialog.rs"]
pub mod goto_dialog;
#[path = "goto/picker.rs"]
pub mod goto_picker;
#[path = "surfaces/code/git.rs"]
pub mod git_surface;
#[path = "surfaces/agent/handoffs.rs"]
pub mod handoffs_surface;
#[path = "fields/input.rs"]
pub mod input;
#[path = "fields/kbd.rs"]
pub mod kbd;
#[path = "surfaces/platform/machines.rs"]
pub mod machines_surface;
#[path = "surfaces/platform/mcp.rs"]
pub mod mcp_surface;
#[path = "overlays/menu.rs"]
pub mod menu;
#[path = "feedback/middle_truncate.rs"]
pub mod middle_truncate;
#[path = "feedback/notice_toasts.rs"]
pub mod notice_toasts;
#[path = "overlays/overlay.rs"]
pub mod overlay;
#[path = "layout/pane_grid.rs"]
pub mod pane_grid;
#[path = "overlays/popover.rs"]
pub mod popover;
#[path = "surfaces/code/project_scripts_surface.rs"]
pub mod project_scripts_surface;
#[path = "surfaces/code/projects.rs"]
pub mod projects_surface;
#[path = "actions/refresh_icon.rs"]
pub mod refresh_icon;
#[path = "layout/scroll_area.rs"]
pub mod scroll_area;
#[path = "surfaces/platform/secrets.rs"]
pub mod secrets_surface;
#[path = "fields/select.rs"]
pub mod select;
#[path = "layout/separator.rs"]
pub mod separator;
#[path = "surfaces/agent/sessions.rs"]
pub mod sessions_surface;
#[path = "overlays/settings_modal.rs"]
pub mod settings_modal;
#[path = "overlays/sheet.rs"]
pub mod sheet;
#[path = "nav/shell_rows.rs"]
pub mod shell_rows;
#[path = "actions/show_more.rs"]
pub mod show_more;
#[path = "nav/sidebar.rs"]
pub mod sidebar;
#[path = "feedback/skeleton.rs"]
pub mod skeleton;
#[path = "feedback/spinner.rs"]
pub mod spinner;
#[path = "layout/surface.rs"]
pub mod surface;
#[path = "actions/switch.rs"]
pub mod switch;
#[path = "nav/tab_strip.rs"]
pub mod tab_strip;
#[path = "surfaces/platform/textgen.rs"]
pub mod textgen_surface;
#[path = "layout/theme_tiles.rs"]
pub mod theme_tiles;
#[path = "feedback/toast.rs"]
pub mod toast;
#[path = "actions/toggle.rs"]
pub mod toggle;
#[path = "overlays/tooltip.rs"]
pub mod tooltip;
#[path = "surfaces/platform/usage.rs"]
pub mod usage_surface;
#[path = "nav/workspace_sidebar.rs"]
pub mod workspace_sidebar;
pub mod worktrees_surface;
