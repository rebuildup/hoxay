//! Window chrome: hidden titlebar styles (local patch, ADR-0042).
//!
//! Reproduces the Electron `titleBarStyle` contract on macOS:
//! `hiddenInset` maps to `NSWindowStyleMaskFullSizeContentView` +
//! transparent titlebar + hidden title, with the traffic-light buttons
//! repositioned into the content area.

// Scope: this module and its children. Every `unsafe` block has a `// SAFETY:` comment.
#![allow(unsafe_code)] // Objective-C messaging and runtime

use objc2::encode::{Encode, Encoding};
use objc2::runtime::{AnyObject, Bool};
use objc2::msg_send;
use winit::window::Window;

use super::ns_view;
use crate::TitleBarStyle;

// NSWindow constants (AppKit).
const NS_WINDOW_STYLE_MASK_FULL_SIZE_CONTENT_VIEW: usize = 1 << 15;
const NS_WINDOW_TITLE_HIDDEN: isize = 1;
const NS_WINDOW_TITLEBAR_SEPARATOR_STYLE_NONE: isize = 1;
// NSWindowButton: close, miniaturize, zoom.
const BUTTONS: [usize; 3] = [0, 1, 2];

/// `NSPoint { x, y }`.
#[repr(C)]
#[derive(Clone, Copy)]
struct NsPoint {
    x: f64,
    y: f64,
}

/// `NSSize { width, height }`.
#[repr(C)]
#[derive(Clone, Copy)]
struct NsSize {
    w: f64,
    h: f64,
}

/// `NSRect { origin, size }`.
#[repr(C)]
#[derive(Clone, Copy)]
struct NsRect {
    origin: NsPoint,
    size: NsSize,
}

// SAFETY: matches Foundation's 64-bit geometry structs — two `CGFloat`
// (`double`) fields each, `#[repr(C)]`, same order as CoreGraphics.
unsafe impl Encode for NsPoint {
    const ENCODING: Encoding =
        Encoding::Struct("CGPoint", &[Encoding::Double, Encoding::Double]);
}
// SAFETY: see `NsPoint`.
unsafe impl Encode for NsSize {
    const ENCODING: Encoding =
        Encoding::Struct("CGSize", &[Encoding::Double, Encoding::Double]);
}
// SAFETY: `NSRect` nests `NSPoint` + `NSSize` (identical layouts).
unsafe impl Encode for NsRect {
    const ENCODING: Encoding = Encoding::Struct(
        "CGRect",
        &[
            Encoding::Struct("CGPoint", &[Encoding::Double, Encoding::Double]),
            Encoding::Struct("CGSize", &[Encoding::Double, Encoding::Double]),
        ],
    );
}

pub(super) fn ns_window(window: &Window) -> Option<*mut AnyObject> {
    let view = ns_view(window)?;
    // SAFETY: `view` is a valid NSView and callers run on the main
    // thread; `window` on it is a valid NSWindow, used immediately.
    unsafe {
        let ns_window: *mut AnyObject = msg_send![view, window];
        ns_window.as_ref()?;
        Some(ns_window)
    }
}

/// Applies the requested title bar style to a freshly created window.
/// No-op for `TitleBarStyle::Default` and non-macOS callers.
pub(crate) fn apply_title_bar(window: &Window, style: &TitleBarStyle) {
    let TitleBarStyle::HiddenInset {
        traffic_light_position,
    } = style
    else {
        return;
    };
    let Some(ns_window) = ns_window(window) else {
        return;
    };
    // SAFETY: `ns_window` is a live NSWindow on the main thread.
    unsafe {
        // Full-size content view + transparent, hidden titlebar.
        let mask: usize = msg_send![ns_window, styleMask];
        let _: () = msg_send![
            ns_window,
            setStyleMask: mask | NS_WINDOW_STYLE_MASK_FULL_SIZE_CONTENT_VIEW
        ];
        let yes: Bool = true.into();
        let _: () = msg_send![ns_window, setTitlebarAppearsTransparent: yes];
        let _: () = msg_send![
            ns_window,
            setTitleVisibility: NS_WINDOW_TITLE_HIDDEN
        ];
        let _: () = msg_send![
            ns_window,
            setTitlebarSeparatorStyle: NS_WINDOW_TITLEBAR_SEPARATOR_STYLE_NONE
        ];
        // Window dragging goes through the drag-region API, not
        // `movableByWindowBackground`: that would make every non-client
        // pixel draggable, diverging from the Electron contract where
        // only `-webkit-app-region: drag` areas move the window.

        if let Some((x, y)) = traffic_light_position {
            position_traffic_lights(ns_window, f64::from(*x), f64::from(*y));
        }
    }
}

/// Re-applies the mutable parts of the title bar style after the
/// window frame or theme changed — Electron's `syncMacosWindowButtons`
/// / `syncWindowChrome` analogue. Only traffic-light placement moves
/// on macOS; the styleMask/titlebar flags are set once at creation.
pub(crate) fn sync_title_bar(window: &Window, style: &TitleBarStyle) {
    let TitleBarStyle::HiddenInset {
        traffic_light_position: Some((x, y)),
    } = style
    else {
        return;
    };
    let Some(ns_window) = ns_window(window) else {
        return;
    };
    // SAFETY: `ns_window` is a live NSWindow on the main thread.
    unsafe {
        position_traffic_lights(ns_window, f64::from(*x), f64::from(*y));
    }
}

/// Moves the three traffic-light buttons so the group sits with its
/// top-left at (`x`, `y`) logical px from the window's top-left —
/// Electron's `trafficLightPosition` semantics.
///
/// The buttons live in the titlebar container, whose height is the
/// window frame minus `contentLayoutRect` — NOT the full window
/// height. Measuring against `frame` flings the buttons roughly one
/// window-height above the window (verified on device: the AX frame
/// lands at `window.top - (frame.h - titlebar.h)`, offscreen and
/// unclickable). This mirrors GPUI's `move_traffic_light`.
///
/// # Safety
///
/// `ns_window` is a live NSWindow on the main thread.
unsafe fn position_traffic_lights(ns_window: *mut AnyObject, x: f64, y: f64) {
    // SAFETY: caller guarantees a live NSWindow on the main thread.
    unsafe {
        let frame: NsRect = msg_send![ns_window, frame];
        let content: NsRect = msg_send![ns_window, contentLayoutRect];
        let titlebar_h = frame.size.h - content.size.h;

        let mut frames = [NsRect {
            origin: NsPoint { x: 0.0, y: 0.0 },
            size: NsSize { w: 0.0, h: 0.0 },
        }; 3];
        let mut present = [false; 3];
        for (i, button_type) in BUTTONS.iter().enumerate() {
            let button: *mut AnyObject =
                msg_send![ns_window, standardWindowButton: *button_type];
            if button.is_null() {
                continue;
            }
            frames[i] = msg_send![button, frame];
            present[i] = true;
        }
        if !present[0] || !present[1] || !present[2] {
            return;
        }
        // Real inter-button spacing beats a fixed pitch across macOS
        // versions (GPUI measures it the same way).
        let spacing = frames[1].origin.x - frames[0].origin.x;
        let origin_y = titlebar_h - y - frames[0].size.h;
        for (i, button_type) in BUTTONS.iter().enumerate() {
            let button: *mut AnyObject =
                msg_send![ns_window, standardWindowButton: *button_type];
            if button.is_null() {
                continue;
            }
            let mut f = frames[i];
            f.origin.x = x + i as f64 * spacing;
            f.origin.y = origin_y;
            // SAFETY: `setFrame:` takes an `NSRect` by value.
            let _: () = msg_send![button, setFrame: f];
        }
    }
}
