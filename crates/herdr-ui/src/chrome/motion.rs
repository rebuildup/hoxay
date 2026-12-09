//! `prefers-reduced-motion` OS query (issue #807) — the native
//! equivalent of the media query `visibleAnimation.ts`,
//! `sidebarListMotion.ts` and the CSS `motion-safe:` variant read
//! upstream. [`AppView`] samples it once per render and publishes the
//! result through `ui_kit::metrics::set_reduced_motion`, which the
//! animated primitives consult like the CSS gates do.

/// The OS "reduce motion" accessibility flag. `false` on platforms
/// without a queryable setting — hoxay ships macOS and Windows 11,
/// where the two arms below cover the real targets.
#[cfg(target_os = "macos")]
// `sel_impl!` (pulled in by `msg_send!`) emits a `cargo-clippy` cfg the
// workspace does not declare — the warning is macro-internal.
#[allow(unexpected_cfgs)]
pub fn os_reduced_motion() -> bool {
    use objc::msg_send;
    use objc::runtime::{Class, Object};
    use objc::sel;
    use objc::sel_impl;
    let Some(cls) = Class::get("NSWorkspace") else {
        return false;
    };
    let ws: *mut Object = unsafe { msg_send![cls, sharedWorkspace] };
    if ws.is_null() {
        return false;
    }
    // `-[NSWorkspace accessibilityDisplayShouldReduceMotion]` — the
    // AppKit-side source of `prefers-reduced-motion: reduce`.
    unsafe { msg_send![ws, accessibilityDisplayShouldReduceMotion] }
}

/// `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)` — nonzero means
/// window animation is enabled, so reduced motion is its absence. This
/// is the Win32 input Chromium's `prefers-reduced-motion` consults.
#[cfg(target_os = "windows")]
pub fn os_reduced_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
    };
    let mut animation_enabled = 0i32;
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            &mut animation_enabled as *mut i32 as *mut core::ffi::c_void,
            0,
        )
    };
    ok != 0 && animation_enabled == 0
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn os_reduced_motion() -> bool {
    false
}
