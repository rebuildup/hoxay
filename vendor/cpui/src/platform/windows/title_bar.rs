//! Window chrome: hidden titlebar styling (local patch, ADR-0042).
//!
//! `HiddenOverlay` implements the Electron `titleBarStyle: "hidden"` +
//! `titleBarOverlay` contract on Windows:
//!
//! - **Caption removal with retained resize/snap.** winit's
//!   `with_decorations(false)` is deliberately not used: it drops the
//!   whole non-client frame, including the resize borders and the snap
//!   layouts (Win+arrow, drag-to-edge) they provide. Instead the Win32
//!   route clears `WS_CAPTION` only — `WS_THICKFRAME`,
//!   `WS_MINIMIZEBOX`, `WS_MAXIMIZEBOX` and `WS_SYSMENU` stay — then
//!   `SetWindowPos(SWP_FRAMECHANGED)` makes Windows rebuild the frame.
//!   **This alone is not sufficient on Windows 11** (verified on build
//!   26320.10022, hoxay #1045): winit owns the wndproc and, because the
//!   window was created with `MARKER_DECORATIONS`, its `WM_NCCALCSIZE`
//!   handler always delegates to `DefWindowProc`, so the standard
//!   frame metrics keep drawing the caption even after the style bits
//!   are cleared. `strip_caption` therefore also installs a
//!   `GWLP_WNDPROC` subclass (`captionless_wndproc`) that intercepts
//!   `WM_NCCALCSIZE`: with `wparam != 0` it returns the proposed
//!   window rect as the client rect (zero non-client area), or the
//!   monitor work area when maximized — mirroring winit's own
//!   undecorated path. It delegates normal window messages to the
//!   original wndproc via `CallWindowProcW`. The remaining thick-frame
//!   border is the invisible resize border (about one `SM_CXSIZEFRAME`
//!   inset, ~8 px at 96 DPI); the top strip of it overlaps the top of
//!   the client area and still resizes.
//! - **Glass frame.** `DwmExtendFrameIntoClientArea` with -1 margins on
//!   all sides (the "sheet of glass" recipe used by Chromium-derived
//!   custom frames) keeps DWM drawing the frame, rounded corners and
//!   border hit-testing while the caption is gone. Applied once at
//!   creation; the window is still invisible then, so there is no
//!   flicker.
//! - **Drag.** `captionless_wndproc` forwards `WM_NCHITTEST` untouched,
//!   so the ~8 px thick-frame border keeps native `HT*` hit-testing and
//!   `Window::drag_window` still posts `WM_NCLBUTTONDOWN`/`HTCAPTION`
//!   itself — cpui's `Container::window_drag` regions move the window
//!   with no extra code.
//! - **Caption buttons.** With the caption gone Windows draws no
//!   min/max/close, so the app draws them in the overlay band and calls
//!   `Ui::minimize_window` / `Ui::toggle_maximized` /
//!   `Ui::is_maximized` / `Ui::request_close_window` (wired through
//!   `FrameOutput` to `set_minimized`/`set_maximized`). This matches
//!   how Electron's overlay buttons are app-rendered rather than
//!   system-rendered.
//! - **Themed band.** `HiddenOverlay`'s `height`/`color`/
//!   `symbol_color` drive `DWMWA_CAPTION_COLOR`/`DWMWA_TEXT_COLOR` (the
//!   non-client caption colors, still used for the remaining frame
//!   parts and any system-drawn caption UI) plus immersive dark mode in
//!   step with the app appearance. `height` is the app's contract: the
//!   shell reserves that many logical pixels at the top of the client
//!   area for the drag strip and caption buttons — there is no OS
//!   inset to query, the band is entirely client-drawn.
//!
//! `HiddenInset` is a macOS style; on Windows it maps to the dark-mode
//! sync only, like before.
//!
//! Verification level: the module compiles for
//! `x86_64-pc-windows-msvc` and macOS; on real hardware (Windows 11
//! build 26320.10022) a probe confirmed the double-caption defect this
//! subclass fixes — the wndproc path itself still needs a Windows
//! desktop pass to confirm snap layouts, snap-preview and the
//! invisible top resize strip behave as documented.

// Scope: this module. Every `unsafe` block has a `// SAFETY:` comment.
#![allow(unsafe_code)] // Win32 window-style, DWM and wndproc-subclass APIs

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITORINFO, MONITOR_DEFAULTTONULL, MonitorFromRect,
};
use windows_sys::Win32::UI::Controls::MARGINS;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CallWindowProcW, DefWindowProcW, GWLP_WNDPROC, GWL_STYLE, GetSystemMenu,
    GetWindowLongPtrW, IsZoomed, MF_STRING, NCCALCSIZE_PARAMS, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WM_NCCALCSIZE,
    WM_NCDESTROY, WM_SYSCOMMAND, WNDPROC, WS_CAPTION,
};

use super::appearance;
use crate::{Color, TitleBarStyle};

// GetSystemMenu reserves IDs at and above 0xF000 for native commands.
const FULLSCREEN_COMMAND: usize = 0x1a00;

struct WindowSubclass {
    previous: WNDPROC,
    toggle_fullscreen: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// Adds a fullscreen command to the native window menu (Alt+Space).
/// The callback queues work on the event loop, outside the window procedure.
pub(crate) fn install_window_menu(
    window: &Window,
    toggle_fullscreen: impl Fn() + Send + Sync + 'static,
) {
    let Some(hwnd) = hwnd(window) else {
        return;
    };
    let key = hwnd as usize;
    let should_install = subclasses()
        .lock()
        .ok()
        .is_some_and(|map| map.get(&key).is_some_and(|state| state.toggle_fullscreen.is_none()));
    if !should_install {
        return;
    }
    let label: Vec<u16> = "Toggle Full Screen".encode_utf16().chain([0]).collect();
    // SAFETY: the live HWND belongs to this thread, which owns the system
    // menu. AppendMenuW copies the NUL-terminated label before it returns.
    let installed = unsafe {
        let menu = GetSystemMenu(hwnd, 0);
        !menu.is_null() && AppendMenuW(menu, MF_STRING, FULLSCREEN_COMMAND, label.as_ptr()) != 0
    };
    if installed
        && let Ok(mut map) = subclasses().lock()
        && let Some(state) = map.get_mut(&key)
    {
        state.toggle_fullscreen = Some(Arc::new(toggle_fullscreen));
    }
}


/// Applies the requested title bar style. `Default` keeps winit's frame.
/// `theme` resolves `None` `HiddenOverlay` colors to the live theme.
pub(crate) fn apply_title_bar(window: &Window, style: &TitleBarStyle, theme: &crate::Theme) {
    if matches!(style, TitleBarStyle::Default) {
        return;
    }
    let (colors, remove_caption) = chrome(style, theme);
    let Some(hwnd) = hwnd(window) else {
        return;
    };
    // SAFETY: `hwnd` is this window's live handle on the main thread;
    // each call passes an attribute value of the size documented for it.
    unsafe {
        apply_dwm(hwnd, colors);
        if remove_caption {
            strip_caption(hwnd);
        }
    }
}

/// Re-applies only the mutable DWM attributes (immersive dark mode and
/// the `HiddenOverlay` caption/text colors) — the `sync_title_bar`
/// analogue for `ThemeChanged`. The `WS_CAPTION` surgery is creation-
/// time only and must not re-run on every resize/frame.
pub(crate) fn sync_title_bar(window: &Window, style: &TitleBarStyle, theme: &crate::Theme) {
    if matches!(style, TitleBarStyle::Default) {
        return;
    }
    let (colors, _) = chrome(style, theme);
    let Some(hwnd) = hwnd(window) else {
        return;
    };
    // SAFETY: `hwnd` is this window's live handle on the main thread.
    unsafe {
        apply_dwm(hwnd, colors);
    }
}

/// `(caption, text)` colors for `HiddenOverlay`, whether the caption is
/// removed, and early-out for `Default`. `None` color fields resolve to
/// the live theme's `surface`/`foreground` so an appearance flip
/// re-tints the DWM caption attributes on the next sync.
fn chrome(style: &TitleBarStyle, theme: &crate::Theme) -> (Option<(Color, Color)>, bool) {
    match style {
        TitleBarStyle::Default => (None, false),
        TitleBarStyle::HiddenInset { .. } => (None, false),
        TitleBarStyle::HiddenOverlay {
            color,
            symbol_color,
            ..
        } => (
            Some((
                color.unwrap_or(theme.surface),
                symbol_color.unwrap_or(theme.foreground),
            )),
            true,
        ),
    }
}

/// Sets immersive dark mode in step with the app appearance, plus the
/// `HiddenOverlay` caption/text colors when given.
///
/// # Safety
///
/// `hwnd` must be a live window owned by the calling thread; each call
/// passes an attribute value of the size documented for it.
unsafe fn apply_dwm(hwnd: HWND, colors: Option<(Color, Color)>) {
    // SAFETY: covered by the caller's contract.
    unsafe {
        // Keep the caption in step with the app appearance. winit's
        // `set_theme` does the same on theme changes; setting it here
        // too keeps creation order-independent.
        let dark = i32::from(appearance::dark());
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&raw const dark).cast(),
            size_of::<i32>() as u32,
        );
        if let Some((background, glyphs)) = colors {
            let caption = colorref(background);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR as u32,
                (&raw const caption).cast(),
                size_of::<u32>() as u32,
            );
            let text = colorref(glyphs);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TEXT_COLOR as u32,
                (&raw const text).cast(),
                size_of::<u32>() as u32,
            );
        }
    }
}

/// Removes `WS_CAPTION` while keeping the thick resize frame, installs
/// the `WM_NCCALCSIZE` wndproc subclass that makes the style removal
/// actually take effect, then extends the DWM glass frame over the
/// whole window.
///
/// `WS_CAPTION` (`WS_BORDER | WS_DLGFRAME`) is the only style cleared:
/// `WS_THICKFRAME`, `WS_MINIMIZEBOX`, `WS_MAXIMIZEBOX` and `WS_SYSMENU`
/// stay, so the invisible resize border, edge-snap layouts and the
/// system menu survive — unlike `with_decorations(false)`, which drops
/// the entire non-client frame.
///
/// On Windows 11 (verified on build 26320.10022, hoxay #1045) clearing
/// `WS_CAPTION` after creation has **no effect on non-client metrics**:
/// `ClientToScreen(0,0)` still reports the client origin below the
/// caption strip. winit's wndproc owns `WM_NCCALCSIZE` and, because
/// the window was created decorated (`WindowFlags::MARKER_DECORATIONS`),
/// delegates it to `DefWindowProc` — the standard frame path. The
/// `GWLP_WNDPROC` subclass below therefore bypasses winit's decorated-
/// frame branch for that message.
///
/// # Safety
///
/// `hwnd` must be a live window owned by the calling thread.
unsafe fn strip_caption(hwnd: HWND) {
    // SAFETY: caller guarantees `hwnd` is live; `SetWindowLongPtrW` on
    // `GWL_STYLE`/`GWLP_WNDPROC` only rewrites the bits/proc we supply,
    // and `SetWindowPos`/`DwmExtendFrameIntoClientArea` take no
    // ownership.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        // 0 means the call failed (a live window always has style bits);
        // writing it back would strip the whole frame.
        if style != 0 {
            let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(WS_CAPTION as isize));
        }
        install_captionless_wndproc(hwnd);
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        // "Sheet of glass": negative margins extend the frame across the
        // whole window so DWM keeps drawing the border, rounded corners
        // and resize hit-testing with no caption. The client area is
        // unchanged — `GetClientRect` still excludes the thick-frame
        // border, so layout metrics are unaffected.
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &raw const margins);
    }
}

/// State of subclassed windows, keyed by `HWND` value.
/// hoxay runs a single window, but the map is correct for any count —
/// and dropping entries on `WM_NCDESTROY` keeps a recycled `HWND`
/// value from resolving to a stale proc.
fn subclasses() -> &'static Mutex<HashMap<usize, WindowSubclass>> {
    static MAP: OnceLock<Mutex<HashMap<usize, WindowSubclass>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// `WNDPROC` back to the `isize` `SetWindowLongPtrW` expects. A `None`
/// proc cannot be installed, so it maps to 0.
fn wndproc_isize(proc: WNDPROC) -> isize {
    proc.map_or(0, |f| f as usize) as isize
}

/// Subclasses `hwnd`'s wndproc with `captionless_wndproc`, recording the
/// previous proc so it can be forwarded (and restored on destroy).
///
/// # Safety
///
/// `hwnd` must be a live window owned by the calling thread.
unsafe fn install_captionless_wndproc(hwnd: HWND) {
    // SAFETY: caller guarantees `hwnd` is live; `SetWindowLongPtrW` on
    // `GWLP_WNDPROC` swaps the window proc for `captionless_wndproc`.
    unsafe {
        let new_proc: WNDPROC = Some(captionless_wndproc);
        let old = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, wndproc_isize(new_proc));
        // 0 means the call failed — or the previous proc was null,
        // impossible for a winit window. Either way there is nothing
        // safe to forward to, so leave the window untouched.
        if old == 0 {
            return;
        }
        // SAFETY: `old` is the window's previous wndproc address as
        // returned by `SetWindowLongPtrW`; reinterpreting it as the
        // matching fn-pointer type is the documented subclass contract.
        let previous: WNDPROC = std::mem::transmute::<isize, WNDPROC>(old);
        if let Ok(mut map) = subclasses().lock() {
            map.insert(
                hwnd as usize,
                WindowSubclass {
                    previous,
                    toggle_fullscreen: None,
                },
            );
        } else {
            // A poisoned map must not strand the subclass: restore the
            // original proc so messages reach winit again.
            let _ = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, wndproc_isize(previous));
        }
    }
}

/// Subclass wndproc installed by `install_captionless_wndproc`.
///
/// Handles `WM_NCCALCSIZE` with `wparam != 0` and the window-menu fullscreen command.
/// `params.rgrc[0]` already holds the proposed window rect, so leaving
/// it untouched makes the client area cover the whole window — zero
/// non-client area, no caption. When maximized the client is instead
/// clamped to the monitor work area, mirroring winit's own
/// undecorated `WM_NCCALCSIZE` handling (`MonitorFromRect` +
/// `GetMonitorInfoW`, not `MonitorFromWindow`, per the WebView2 edge
/// case winit documents). The system-menu callback queues a fullscreen toggle.
/// Every other message — including
/// `WM_NCHITTEST`, so native resize borders, edge-snap and the system
/// menu survive — is forwarded to the original wndproc. `WM_NCDESTROY`
/// restores the original proc and drops the map entry before
/// forwarding, so HWND reuse cannot hit a stale entry.
///
/// # Safety
///
/// Windows calls this on the window's thread with a live `hwnd`.
unsafe extern "system" fn captionless_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCALCSIZE && wparam != 0 {
        // SAFETY: the WM_NCCALCSIZE contract guarantees `lparam` points
        // to a valid NCCALCSIZE_PARAMS when `wparam` is nonzero.
        let params = unsafe { &mut *(lparam as *mut NCCALCSIZE_PARAMS) };
        // SAFETY: `hwnd` is this window; `IsZoomed`, `MonitorFromRect`
        // and `GetMonitorInfoW` take no ownership and cannot fail in a
        // way that invalidates `params`.
        unsafe {
            if IsZoomed(hwnd) != 0 {
                let monitor = MonitorFromRect(&params.rgrc[0], MONITOR_DEFAULTTONULL);
                let mut info: MONITORINFO = std::mem::zeroed();
                info.cbSize = size_of::<MONITORINFO>() as u32;
                if GetMonitorInfoW(monitor, &mut info) != 0 {
                    params.rgrc[0] = info.rcWork;
                }
            }
        }
        return 0;
    }

    if msg == WM_SYSCOMMAND && wparam == FULLSCREEN_COMMAND {
        let toggle_fullscreen = subclasses()
            .lock()
            .ok()
            .and_then(|map| map.get(&(hwnd as usize))?.toggle_fullscreen.clone());
        if let Some(toggle_fullscreen) = toggle_fullscreen {
            toggle_fullscreen();
            return 0;
        }
    }

    // The guard is dropped at the end of each `let` — `previous` is an
    // owned `Option<WNDPROC>` — so `CallWindowProcW` below can never
    // deadlock on a nested message re-entering this wndproc.
    let previous = if msg == WM_NCDESTROY {
        subclasses()
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&(hwnd as usize)).map(|state| state.previous))
    } else {
        subclasses()
            .lock()
            .ok()
            .and_then(|map| map.get(&(hwnd as usize)).map(|state| state.previous))
    };
    let Some(previous) = previous else {
        // No recorded proc (e.g. the entry was already removed): fall
        // back to default handling rather than dropping the message.
        // SAFETY: `DefWindowProcW` performs standard message handling.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    if msg == WM_NCDESTROY {
        // Restore the original wndproc before forwarding so a recycled
        // HWND value cannot inherit the subclass.
        // SAFETY: `previous` was this window's wndproc before the
        // subclass; `SetWindowLongPtrW` restores it.
        let _ = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, wndproc_isize(previous)) };
    }
    // SAFETY: `previous` is the original wndproc for this window;
    // `CallWindowProcW` forwards the message with unchanged arguments.
    unsafe { CallWindowProcW(previous, hwnd, msg, wparam, lparam) }
}

/// The window's `HWND`, or `None` if the handle is not Win32.
fn hwnd(window: &Window) -> Option<HWND> {
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win) => Some(win.hwnd.get() as HWND),
        _ => None,
    }
}

/// `Color` (sRGB 0–1) as a Win32 `COLORREF` (`0x00bbggrr`).
fn colorref(color: Color) -> u32 {
    let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(color.b) << 16) | (channel(color.g) << 8) | channel(color.r)
}
