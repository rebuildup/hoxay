//! Window-chrome geometry — port of `src/lib/desktop/controlsOverlay.ts`,
//! `src/workspaceTitlebar.ts`, the platform helpers in `src/lib/prefs/shared.ts`
//! (`isMacPlatform`/`isWindowsPlatform`), and the `--workspace-*` custom
//! properties they feed in `src/index.css`.
//!
//! The DOM/WCO measurement halves (`navigator.windowControlsOverlay`,
//! `documentElement.classList`, `env(titlebar-area-*)`) have no cpui
//! analogue — native window chrome belongs to the windowing layer — so
//! this module exposes the *decisions* as pure functions over an
//! [`OverlayGeometry`] the host supplies (or `None` on platforms without
//! an overlay API). Layout code consumes [`WindowChrome`] instead of
//! reading CSS variables.
//!
//! Recorded residuals:
//!
//! - `COLLAPSED_SIDEBAR_TITLEBAR_INSET_CLASS` is a CSS selector with no
//!   cpui analogue; the inset *value* it resolves to is
//!   [`WindowChrome::titlebar_content_left`].
//! - `syncDocumentElectronPlatformClasses` only toggles styling hooks;
//!   the platform *decision* it encodes is [`ShellPlatform`].
//! - `env(safe-area-inset-*)` has no cpui source; callers pass measured
//!   insets into [`WindowChrome::new`].

/// `MACOS_TITLEBAR_HEIGHT` — traffic lights stay inside the topbar at
/// every zoom level on macOS (no overlay API there).
pub const MACOS_TITLEBAR_HEIGHT: f32 = 52.0;

/// `--workspace-topbar-height` base value (`index.css`).
pub const TOPBAR_HEIGHT: f32 = 52.0;

/// `.wco` variant floor: `max(40px, env(titlebar-area-height, 52px))`.
pub const WCO_TOPBAR_HEIGHT_MIN: f32 = 40.0;

/// Pen ESIWs uses the native overlay height for the Windows product topbar.
pub const PRODUCT_TOPBAR_HEIGHT: f32 = if cfg!(windows) {
    WCO_TOPBAR_HEIGHT_MIN
} else {
    TOPBAR_HEIGHT
};

/// `--workspace-titlebar-control-size` (1.75rem).
pub const TITLEBAR_CONTROL_SIZE: f32 = 28.0;

/// `--workspace-titlebar-control-gap` / `--workspace-gutter` (0.75rem).
pub const TITLEBAR_CONTROL_GAP: f32 = 12.0;

/// `getTitlebarAreaRect()` projection — the WCO caption-strip bounds in
/// logical pixels, matching `DOMRect`'s `x`/`y`/`width`/`height`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayGeometry {
    /// `overlay.visible` — the `.wco` class toggle.
    pub visible: bool,
    /// `getTitlebarAreaRect().x` (`titlebar-area-x`).
    pub x: f32,
    /// `getTitlebarAreaRect().y` (`titlebar-area-y`).
    /// Doubles as `titlebar-area-y` for `--workspace-controls-top`.
    pub y: f32,
    /// `getTitlebarAreaRect().width` (`titlebar-area-width`).
    pub width: f32,
    /// `getTitlebarAreaRect().height` (`titlebar-area-height`).
    pub height: f32,
    /// `getTitlebarAreaRect().bottom` — used by
    /// [`native_titlebar_height`] for the Settings modal offset.
    pub bottom: f32,
}

/// `getElectronPlatformClassNames` decision, minus the CSS classes
/// themselves: `electron` on every desktop, plus `electron-windows`
/// only on Windows (`isWindowsPlatform`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellPlatform {
    /// `isMacPlatform` — macOS (and iOS, unreachable for this app).
    Mac,
    /// `isWindowsPlatform` — the only platform getting the extra class.
    Windows,
    /// Everything else (`electron` class only).
    Other,
}

/// Host platform classification. The TS reads `navigator.platform`;
/// cpui targets are compile-time, so this is a `cfg!` projection — the
/// string predicates stay in [`is_mac_platform_str`]/
/// [`is_windows_platform_str`] for parity tests and any host that does
/// have a runtime platform string.
pub fn host_platform() -> ShellPlatform {
    if cfg!(target_os = "macos") {
        ShellPlatform::Mac
    } else if cfg!(target_os = "windows") {
        ShellPlatform::Windows
    } else {
        ShellPlatform::Other
    }
}

/// `isMacPlatform(platform)` — `/mac|iphone|ipad|ipod/i`.
pub fn is_mac_platform_str(platform: &str) -> bool {
    let p = platform.to_ascii_lowercase();
    p.contains("mac") || p.contains("iphone") || p.contains("ipad") || p.contains("ipod")
}

/// `isWindowsPlatform(platform)` — `/^win(dows)?/i`.
pub fn is_windows_platform_str(platform: &str) -> bool {
    let p = platform.to_ascii_lowercase();
    p.starts_with("win")
}

/// Resolved window-chrome metrics for one frame. The host builds this
/// from the platform window (WCO rect where the OS exposes one, `None`
/// elsewhere) plus measured safe-area insets, then layout reads the
/// fields instead of CSS custom properties.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowChrome {
    /// `.wco` active — `overlay !== null && overlay.visible`.
    pub wco_active: bool,
    /// `--workspace-topbar-height`.
    pub topbar_height: f32,
    /// `--native-titlebar-height` (`env(titlebar-area-height, 0px)` under
    /// `.wco`, else 0).
    pub native_titlebar_height: f32,
    /// `--workspace-controls-top`.
    pub controls_top: f32,
    /// `--workspace-controls-left`.
    pub controls_left: f32,
    /// `--workspace-controls-right` — distance from the right edge, so
    /// callers compute `viewport_width - controls_right` like the CSS
    /// `100vw - …` expression does.
    pub controls_right: f32,
    /// `--workspace-titlebar-content-left` — the collapsed-sidebar
    /// titlebar inset (`controls_left + control_size + control_gap`).
    pub titlebar_content_left: f32,
}

impl WindowChrome {
    /// Resolve chrome metrics. `overlay` is the host's WCO projection
    /// (`None` on macOS and platforms without the API);
    /// `safe_area_left`/`safe_area_right` stand in for
    /// `env(safe-area-inset-*)` (0 where unmeasured); `viewport_width`
    /// feeds the `100vw - …` right-edge math.
    ///
    /// Mirrors `index.css`: base vars use `safe-area-inset + 0.75rem`
    /// gutters and a 52px topbar; under `.wco` the controls track
    /// `titlebar-area-*` and the topbar becomes
    /// `max(40px, titlebar-area-height)` (the CSS `env()` fallback only
    /// applies when the overlay API is absent, which `visible` rules
    /// out).
    pub fn new(
        overlay: Option<OverlayGeometry>,
        safe_area_left: f32,
        safe_area_right: f32,
        viewport_width: f32,
    ) -> Self {
        let wco = overlay.filter(|o| o.visible);
        let (topbar_height, controls_top, controls_left, controls_right, native_h) = match wco {
            // `.wco`: `max(40px, env(titlebar-area-height, 52px))` — the
            // env fallback only applies when the API is absent, which a
            // visible overlay rules out, so the floor is `max(40, h)`.
            Some(o) => (
                o.height.max(WCO_TOPBAR_HEIGHT_MIN),
                o.y,
                o.x + TITLEBAR_CONTROL_GAP,
                viewport_width - (o.x + o.width) + TITLEBAR_CONTROL_GAP,
                o.height,
            ),
            None => (
                TOPBAR_HEIGHT,
                0.0,
                safe_area_left + TITLEBAR_CONTROL_GAP,
                safe_area_right + TITLEBAR_CONTROL_GAP,
                0.0,
            ),
        };
        WindowChrome {
            wco_active: wco.is_some(),
            topbar_height,
            native_titlebar_height: native_h,
            controls_top,
            controls_left,
            controls_right,
            titlebar_content_left: controls_left + TITLEBAR_CONTROL_SIZE + TITLEBAR_CONTROL_GAP,
        }
    }
}

/// `getNativeTitlebarHeight()` — the Settings modal's top offset:
/// Electron on macOS reports the fixed 52px traffic-light strip;
/// elsewhere a visible overlay contributes its rect bottom; no overlay
/// means 0.
pub fn native_titlebar_height(overlay: Option<OverlayGeometry>, is_electron_mac: bool) -> f32 {
    if is_electron_mac {
        return MACOS_TITLEBAR_HEIGHT;
    }
    overlay.filter(|o| o.visible).map_or(0.0, |o| o.bottom)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlay(x: f32, y: f32, w: f32, h: f32) -> OverlayGeometry {
        OverlayGeometry {
            visible: true,
            x,
            y,
            width: w,
            height: h,
            bottom: y + h,
        }
    }

    #[test]
    fn platform_str_predicates_match_ts_regexes() {
        assert!(is_mac_platform_str("MacIntel"));
        assert!(is_mac_platform_str("iPhone"));
        assert!(!is_mac_platform_str("Win32"));
        assert!(is_windows_platform_str("Win32"));
        assert!(is_windows_platform_str("Windows"));
        assert!(!is_windows_platform_str("Linux x86_64"));
        assert!(!is_windows_platform_str("MacIntel"));
    }

    #[test]
    fn host_platform_is_compile_time() {
        let expected = if cfg!(target_os = "macos") {
            ShellPlatform::Mac
        } else if cfg!(target_os = "windows") {
            ShellPlatform::Windows
        } else {
            ShellPlatform::Other
        };
        assert_eq!(host_platform(), expected);
    }

    #[test]
    fn no_overlay_uses_base_metrics() {
        let c = WindowChrome::new(None, 8.0, 10.0, 1440.0);
        assert!(!c.wco_active);
        assert_eq!(c.topbar_height, TOPBAR_HEIGHT);
        assert_eq!(c.controls_top, 0.0);
        assert_eq!(c.controls_left, 20.0); // 8 + 12
        assert_eq!(c.controls_right, 22.0); // 10 + 12
        assert_eq!(c.native_titlebar_height, 0.0);
        // content-left = controls-left + 28 + 12
        assert_eq!(c.titlebar_content_left, 60.0);
    }

    #[test]
    fn hidden_overlay_is_not_wco() {
        let mut o = overlay(0.0, 0.0, 100.0, 30.0);
        o.visible = false;
        let c = WindowChrome::new(Some(o), 0.0, 0.0, 800.0);
        assert!(!c.wco_active);
        assert_eq!(c.topbar_height, TOPBAR_HEIGHT);
    }

    #[test]
    fn wco_overlay_tracks_titlebar_area() {
        // 30px caption strip at x=100 on a 1440px window.
        let c = WindowChrome::new(Some(overlay(100.0, 4.0, 1240.0, 30.0)), 0.0, 0.0, 1440.0);
        assert!(c.wco_active);
        // max(40, 30) -> 40
        assert_eq!(c.topbar_height, 40.0);
        assert_eq!(c.native_titlebar_height, 30.0);
        assert_eq!(c.controls_top, 4.0);
        assert_eq!(c.controls_left, 112.0); // 100 + 12
                                            // 1440 - (100 + 1240) + 12 = 112
        assert_eq!(c.controls_right, 112.0);
        assert_eq!(c.titlebar_content_left, 152.0);
    }

    #[test]
    fn wco_tall_strip_wins_over_floor() {
        let c = WindowChrome::new(Some(overlay(0.0, 0.0, 800.0, 48.0)), 0.0, 0.0, 800.0);
        assert_eq!(c.topbar_height, 48.0);
    }

    #[test]
    fn native_titlebar_height_prefers_macos_constant() {
        assert_eq!(native_titlebar_height(None, true), MACOS_TITLEBAR_HEIGHT);
        assert_eq!(
            native_titlebar_height(Some(overlay(0.0, 0.0, 100.0, 30.0)), true),
            MACOS_TITLEBAR_HEIGHT
        );
        assert_eq!(
            native_titlebar_height(Some(overlay(0.0, 2.0, 100.0, 30.0)), false),
            32.0
        );
        assert_eq!(native_titlebar_height(None, false), 0.0);
    }
}
