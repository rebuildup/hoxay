//! The application menubar (macOS): builds `NSMenu`s from [`Menu`]
//! specs and routes item actions back through a command callback.
//!
//! winit's built-in menu only carries the app menu (About, Services,
//! Hide, Quit). This replaces it with the application's declared
//! menus. Items with a [`MenuCommand`] get a `cpuiMenuCommand:` action
//! and no explicit target: AppKit's nil-target search walks the
//! responder chain up to `NSApp` and its delegate, which gets the
//! method added at install time (the same IMP-injection pattern as
//! `quit.rs`).

// Scope: this module and its children. Every `unsafe` block has a `// SAFETY:` comment.
#![allow(unsafe_code)] // Objective-C messaging and runtime

use std::ffi::{CStr, c_char};
use std::sync::OnceLock;

use objc2::ffi;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::{class, msg_send, sel};
use winit::window::Window;

use super::clipboard::ns_string;
use super::title_bar::ns_window;
use crate::input::{Key, KeyCode};
use crate::menu::{MenuCommand, MenuEntry, MenuSpec, NativeMenuAction};

/// NSEventModifierFlags bits (AppKit).
const MASK_COMMAND: usize = 1 << 20;
const MASK_OPTION: usize = 1 << 19;
const MASK_CONTROL: usize = 1 << 18;
const MASK_SHIFT: usize = 1 << 17;

/// Selector registered for items that never receive it (submenu
/// parents such as Services); AppKit sends actions to leaf items only.
const INERT_ACTION: &CStr = c"cpuiInertMenuAction:";

/// The installed menu table and the callback chosen items report to.
struct MenuTarget {
    /// `tag` of each routed item indexes this.
    commands: Vec<MenuCommand>,
    command: Box<dyn Fn(MenuCommand) + Send + Sync>,
}

static TARGET: OnceLock<MenuTarget> = OnceLock::new();

/// One built top-level menu.
struct BuiltMenu {
    ns_menu: Retained<AnyObject>,
    title: String,
    window_menu: bool,
}

struct BuiltMenus {
    menus: Vec<BuiltMenu>,
    /// The Services submenu, handed to `NSApp.servicesMenu`.
    services: Option<Retained<AnyObject>>,
}

/// Builds and installs the menubar described by `menus`, replacing
/// winit's default app menu. `command` runs on the main thread for
/// each chosen [`MenuCommand`]. Call once, after the event loop is
/// running (the delegate must exist).
pub(crate) fn install_menus(
    menus: &[MenuSpec],
    command: impl Fn(MenuCommand) + Send + Sync + 'static,
) {
    let mut commands = Vec::new();
    let built = build_menus(menus, &mut commands);
    if built.menus.is_empty() {
        return;
    }

    // SAFETY: on the main thread; the application, its delegate and
    // every built object are live AppKit objects used before release.
    // The added method's signature and encoding ("v@:@", void self
    // _cmd sender) match an NSMenuItem action; adding fails and
    // changes nothing if the class already implements the method.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let delegate: *mut AnyObject = msg_send![app, delegate];
        if delegate.is_null() {
            return;
        }
        let class = ffi::object_getClass(delegate);
        let imp = std::mem::transmute::<MenuCommandImp, Imp>(menu_command);
        let types = c"v@:@".as_ptr().cast::<c_char>();
        ffi::class_addMethod(class.cast_mut(), sel!(cpuiMenuCommand:), imp, types);

        let Some(menubar) = ns_menu("") else {
            return;
        };
        for built_menu in &built.menus {
            let Some(bar_item) = menu_item_ns(&built_menu.title, INERT_ACTION, None) else {
                continue;
            };
            let _: () = msg_send![&*bar_item, setSubmenu: &*built_menu.ns_menu];
            let _: () = msg_send![&*menubar, addItem: &*bar_item];
        }
        let _: () = msg_send![app, setMainMenu: &*menubar];

        if let Some(services) = &built.services {
            let _: () = msg_send![app, setServicesMenu: &**services];
        }
        for built_menu in built.menus.iter().filter(|m| m.window_menu) {
            let _: () = msg_send![app, setWindowsMenu: &*built_menu.ns_menu];
        }

        // The command table is installed only after the menu exists, so
        // a fired item can never index a missing table.
        let _ = TARGET.set(MenuTarget {
            commands,
            command: Box::new(command),
        });
    }
}

/// `toggleFullScreen:` on the window's NSWindow — the native
/// fullscreen transition (Space, menu bar autohide), which winit's
/// borderless fullscreen does not provide.
pub(crate) fn toggle_fullscreen(window: &Window) {
    let Some(ns_window) = ns_window(window) else {
        return;
    };
    // SAFETY: `ns_window` is a live NSWindow on the main thread;
    // `toggleFullScreen:` takes the sender, unused here.
    unsafe {
        let _: () =
            msg_send![ns_window, toggleFullScreen: std::ptr::null_mut::<AnyObject>()];
    }
}

type MenuCommandImp = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);

extern "C-unwind" fn menu_command(_: *mut AnyObject, _: Sel, sender: *mut AnyObject) {
    let Some(target) = TARGET.get() else {
        return;
    };
    // SAFETY: AppKit calls the delegate method on the main thread with
    // the NSMenuItem as sender; `tag` is a valid NSInteger read.
    let tag: isize = unsafe { msg_send![sender, tag] };
    let Some(command) = usize::try_from(tag)
        .ok()
        .and_then(|tag| target.commands.get(tag))
        .copied()
    else {
        return;
    };
    (target.command)(command);
}

/// `(keyEquivalent, modifierMask)` for a [`crate::Shortcut`]; `None`
/// for named keys AppKit cannot express.
fn key_equivalent(shortcut: &crate::Shortcut) -> Option<(String, usize)> {
    let key = match shortcut.key {
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Named(Key::Enter) => "\r".to_string(),
        _ => return None,
    };
    let mask = (shortcut.mods.cmd as usize * MASK_COMMAND)
        | (shortcut.mods.alt as usize * MASK_OPTION)
        | (shortcut.mods.ctrl as usize * MASK_CONTROL)
        | (shortcut.mods.shift as usize * MASK_SHIFT);
    Some((key, mask))
}

/// Selector for a [`NativeMenuAction`] other than `Services`, which
/// builds a submenu instead.
fn native_selector(action: NativeMenuAction) -> &'static CStr {
    match action {
        NativeMenuAction::About => c"orderFrontStandardAboutPanel:",
        NativeMenuAction::Services => unreachable!("Services builds a submenu"),
        NativeMenuAction::Hide => c"hide:",
        NativeMenuAction::HideOthers => c"hideOtherApplications:",
        NativeMenuAction::ShowAll => c"unhideAllApplications:",
        NativeMenuAction::CloseWindow => c"performClose:",
        NativeMenuAction::ArrangeInFront => c"arrangeInFront:",
    }
}

fn ns_menu(title: &str) -> Option<Retained<AnyObject>> {
    // SAFETY: `alloc` results are initialized at once; `ns_string`
    // always returns a valid object for a &str.
    unsafe {
        let menu: Allocated<AnyObject> = msg_send![class!(NSMenu), alloc];
        let title = ns_string(title)?;
        msg_send![menu, initWithTitle: &*title]
    }
}

fn menu_item_ns(title: &str, action: &CStr, key: Option<crate::Shortcut>) -> Option<Retained<AnyObject>> {
    // SAFETY: as in `ns_menu`; `keyEquivalent` gets "" when absent,
    // matching winit's own menu builder.
    unsafe {
        let item: Allocated<AnyObject> = msg_send![class!(NSMenuItem), alloc];
        let title = ns_string(title)?;
        let key_equiv = key.and_then(|s| key_equivalent(&s));
        let key_ns = ns_string(key_equiv.as_ref().map(|(k, _)| k.as_str()).unwrap_or_default())?;
        let item: Option<Retained<AnyObject>> = msg_send![
            item,
            initWithTitle: &*title,
            action: Sel::register(action),
            keyEquivalent: &*key_ns
        ];
        let item = item?;
        if let Some((_, mask)) = key_equiv {
            let _: () = msg_send![&*item, setKeyEquivalentModifierMask: mask];
        }
        Some(item)
    }
}

/// Builds one `NSMenu` per spec. Failed rows are skipped; a spec whose
/// menu cannot be built at all is dropped.
fn build_menus(menus: &[MenuSpec], commands: &mut Vec<MenuCommand>) -> BuiltMenus {
    let mut built = BuiltMenus {
        menus: Vec::new(),
        services: None,
    };
    for menu in menus {
        let Some(menu_obj) = ns_menu(&menu.title) else {
            continue;
        };
        // SAFETY: AppKit objects on the main thread; every result is
        // null-checked before use.
        unsafe {
            for row in &menu.items {
                match row {
                    MenuEntry::Separator => {
                        let separator: *mut AnyObject =
                            msg_send![class!(NSMenuItem), separatorItem];
                        if !separator.is_null() {
                            let _: () = msg_send![&*menu_obj, addItem: separator];
                        }
                    }
                    MenuEntry::Command {
                        title,
                        key,
                        command,
                    } => {
                        let tag = commands.len();
                        commands.push(*command);
                        if let Some(item) =
                            menu_item_ns(title, c"cpuiMenuCommand:", *key)
                        {
                            let _: () = msg_send![&*item, setTag: tag as isize];
                            let _: () = msg_send![&*menu_obj, addItem: &*item];
                        }
                    }
                    MenuEntry::Native {
                        title,
                        key,
                        action: NativeMenuAction::Services,
                    } => {
                        let Some(services) = ns_menu("Services") else {
                            continue;
                        };
                        if let Some(item) = menu_item_ns(title, INERT_ACTION, *key) {
                            let _: () = msg_send![&*item, setSubmenu: &*services];
                            let _: () = msg_send![&*menu_obj, addItem: &*item];
                            built.services = Some(services);
                        }
                    }
                    MenuEntry::Native {
                        title,
                        key,
                        action,
                    } => {
                        if let Some(item) =
                            menu_item_ns(title, native_selector(*action), *key)
                        {
                            let _: () = msg_send![&*menu_obj, addItem: &*item];
                        }
                    }
                }
            }
        }
        built.menus.push(BuiltMenu {
            ns_menu: menu_obj,
            title: menu.title.clone(),
            window_menu: menu.window_menu,
        });
    }
    built
}
