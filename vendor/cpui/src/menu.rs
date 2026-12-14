//! Native application menus (menubar platforms — today macOS only).
//!
//! Menus are declared once on [`Options::menus`](crate::Options::menus);
//! only the main window's list is used, like [`Options::keymap`]. Items
//! either perform a standard AppKit action themselves
//! ([`MenuEntry::Native`]) or reach the app as a [`MenuCommand`]
//! ([`MenuEntry::Command`]). Command shortcuts are injected into the next
//! frame's input, so they take exactly the path a physical key press
//! takes.

use crate::input::Shortcut;

/// What a [`MenuEntry::Command`] does when chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCommand {
    /// Delivered as an input shortcut for one frame — app chords and
    /// widget bindings handle it unchanged.
    Shortcut(Shortcut),
    /// Miniaturize the window.
    Minimize,
    /// Toggle the maximized/zoomed state.
    Zoom,
    /// Request to close the window through the application callback.
    Close,
    /// Quit through the normal close-request path (every window is
    /// asked first, as with Command-Q).
    Quit,
    /// Toggle native fullscreen.
    Fullscreen,
}

/// A standard AppKit action performed by the responder chain, for
/// items the OS already knows how to run (the About panel, Services,
/// Hide…).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeMenuAction {
    /// `orderFrontStandardAboutPanel:`.
    About,
    /// The app's Services submenu (`NSApp.servicesMenu`).
    Services,
    /// `hide:`.
    Hide,
    /// `hideOtherApplications:`.
    HideOthers,
    /// `unhideAllApplications:`.
    ShowAll,
    /// `performClose:` — ask the active window to close as its close button would.
    CloseWindow,
    /// `arrangeInFront:` — raise the app's windows (Window menu).
    ArrangeInFront,
}

/// One row of a [`MenuSpec`].
#[derive(Debug, Clone, PartialEq)]
pub enum MenuEntry {
    /// A separator line.
    Separator,
    /// An item that reaches the app as a [`MenuCommand`].
    Command {
        /// Item title.
        title: String,
        /// Key equivalent shown beside the title; also fires the
        /// command when pressed.
        key: Option<Shortcut>,
        /// What choosing the item does.
        command: MenuCommand,
    },
    /// An item performed by AppKit's responder chain.
    Native {
        /// Item title.
        title: String,
        /// Key equivalent shown beside the title.
        key: Option<Shortcut>,
        /// The standard action.
        action: NativeMenuAction,
    },
}

/// A top-level menubar menu; `title` is its menubar label.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuSpec {
    /// Menubar title.
    pub title: String,
    /// Rows, in order.
    pub items: Vec<MenuEntry>,
    /// Whether this is the Window menu: the platform fills it with the
    /// standard window list (`NSApp.windowsMenu`).
    pub window_menu: bool,
}

impl MenuSpec {
    /// A regular menu.
    pub fn new(title: impl Into<String>, items: Vec<MenuEntry>) -> MenuSpec {
        MenuSpec {
            title: title.into(),
            items,
            window_menu: false,
        }
    }

    /// The Window menu, which receives the standard window list.
    pub fn window_menu(title: impl Into<String>, items: Vec<MenuEntry>) -> MenuSpec {
        MenuSpec {
            title: title.into(),
            items,
            window_menu: true,
        }
    }
}
