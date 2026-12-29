//! Non-color design tokens for the GPUI design system (issue #804).
//!
//! Layout metrics, type scale, font families and motion timings ported
//! from `src/index.css` `:root`. Dispositions for every source custom
//! property are recorded in `docs/design/conformance/ui-kit-token-audit.md`; roles
//! deferred to surface tickets (#805–#808) are not exposed here yet.
//!
//! Units: CSS `rem` resolves at the 16px root; GPUI wants logical px,
//! so all metrics are stored pre-resolved.

use std::time::Duration;

const fn rem(v: f32) -> f32 {
    v * 16.0
}

/// Compact-UI geometry — `--control-radius`, sidebar/command/floating
/// insets, workspace titlebar metrics, scrollbar and z-order
/// (`src/index.css` `:root`).
#[derive(Clone, Copy, Debug)]
pub struct ChromeMetrics {
    /// `--control-radius` / `--radius` (0.5rem = 8px).
    pub control_radius: f32,
    pub radius: f32,
    /// `--sidebar-content-inset` (0.5rem).
    pub sidebar_content_inset: f32,
    /// `--sidebar-control-gap` (0.5rem).
    pub sidebar_control_gap: f32,
    /// `--sidebar-row-content-inset` (0.625rem).
    pub sidebar_row_content_inset: f32,
    /// `--command-shell-inset` (0.5rem).
    pub command_shell_inset: f32,
    /// `--command-content-inset` (1rem).
    pub command_content_inset: f32,
    /// `--floating-content-inset` (0.75rem).
    pub floating_content_inset: f32,
    /// `--workspace-gutter` (0.75rem; 1.25rem at `sm` and up).
    pub workspace_gutter: f32,
    /// `--workspace-gutter` under the `sm` variant (1.25rem).
    pub workspace_gutter_sm: f32,
    /// `--workspace-topbar-height` (52px; `.wco` raises the floor to
    /// `max(40px, titlebar-area-height)`).
    pub workspace_topbar_height: f32,
    /// `--workspace-titlebar-control-size` (1.75rem).
    pub workspace_titlebar_control_size: f32,
    /// `--workspace-titlebar-control-gap` (0.75rem).
    pub workspace_titlebar_control_gap: f32,
    /// `--workspace-titlebar-scroll-fade-height` (1.5rem).
    pub workspace_titlebar_scroll_fade_height: f32,
    /// `--z-sheet` — docked sheets sit below dialogs/popovers (50+).
    pub z_sheet: i32,
    /// `--app-scrollbar-width` (6px).
    pub scrollbar_width: f32,
    /// Scrollbar thumb corner radius (3px, `border-radius` on the
    /// `::-webkit-scrollbar-thumb` rule).
    pub scrollbar_thumb_radius: f32,
}

/// `@theme inline` text sizes (`--text-2xs` … `--text-5xs`) with their
/// paired line heights, resolved to px at the 16px root.
#[derive(Clone, Copy, Debug)]
pub struct TypeScale {
    pub text_2xs: f32,
    pub text_2xs_line_height: f32,
    pub text_3xs: f32,
    pub text_3xs_line_height: f32,
    pub text_4xs: f32,
    pub text_4xs_line_height: f32,
    pub text_5xs: f32,
    pub text_5xs_line_height: f32,
}

/// CSS `cubic-bezier(x1, y1, x2, y2)` control points.
#[derive(Clone, Copy, Debug)]
pub struct Bezier {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

impl Bezier {
    /// Evaluate the curve at `t` (CSS timing-function semantics).
    pub fn sample(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0) as f64;
        if t == 0.0 || t == 1.0 {
            return t as f32;
        }
        // Solve x(u) = t for u, then return y(u).
        let mut u = t;
        for _ in 0..8 {
            let x = bezier_coord(u, self.x1, self.x2) - t;
            if x.abs() < 1e-6 {
                break;
            }
            let dx = bezier_deriv(u, self.x1, self.x2);
            if dx.abs() < 1e-6 {
                break;
            }
            u = (u - x / dx).clamp(0.0, 1.0);
        }
        // Bisection fallback if Newton stalled.
        if (bezier_coord(u, self.x1, self.x2) - t).abs() > 1e-4 {
            let (mut lo, mut hi) = (0.0f64, 1.0f64);
            for _ in 0..32 {
                u = (lo + hi) / 2.0;
                if bezier_coord(u, self.x1, self.x2) < t {
                    lo = u;
                } else {
                    hi = u;
                }
            }
        }
        bezier_coord(u, self.y1, self.y2) as f32
    }

    /// Borrow as an easing closure for `Animation::with_easing`.
    pub fn easing(self) -> impl Fn(f32) -> f32 + 'static {
        move |t| self.sample(t)
    }
}

/// Motion tokens — `--motion-duration-*` and the cubic-bezier easings
/// (`--motion-ease-standard`, `--ease-drawer`).
#[derive(Clone, Copy, Debug)]
pub struct Motion {
    /// `--motion-duration-fast` (120ms).
    pub duration_fast: Duration,
    /// `--motion-duration-base` (200ms).
    pub duration_base: Duration,
    /// `--motion-ease-standard` — cubic-bezier(0.2, 0, 0, 1).
    pub ease_standard: Bezier,
    /// `--ease-drawer` — cubic-bezier(0.32, 0.72, 0, 1).
    pub ease_drawer: Bezier,
}

/// Canonical chrome/layout metrics (`:root` block).
pub fn chrome_metrics() -> ChromeMetrics {
    ChromeMetrics {
        control_radius: rem(0.5),
        radius: rem(0.5),
        sidebar_content_inset: rem(0.5),
        sidebar_control_gap: rem(0.5),
        sidebar_row_content_inset: rem(0.625),
        command_shell_inset: rem(0.5),
        command_content_inset: rem(1.0),
        floating_content_inset: rem(0.75),
        workspace_gutter: rem(0.75),
        workspace_gutter_sm: rem(1.25),
        workspace_topbar_height: 52.0,
        workspace_titlebar_control_size: rem(1.75),
        workspace_titlebar_control_gap: rem(0.75),
        workspace_titlebar_scroll_fade_height: rem(1.5),
        z_sheet: 46,
        scrollbar_width: 6.0,
        scrollbar_thumb_radius: 3.0,
    }
}

/// Canonical small-type scale (`@theme inline` block).
pub fn type_scale() -> TypeScale {
    TypeScale {
        text_2xs: 11.0,               // 0.6875rem
        text_2xs_line_height: 16.0,   // 1 / 0.6875
        text_3xs: 10.0,               // 0.625rem
        text_3xs_line_height: 14.0,   // 0.875 / 0.625
        text_4xs: 8.0,                // 0.5rem
        text_4xs_line_height: 8.0,    // 1
        text_5xs: 7.0,                // 0.4375rem
        text_5xs_line_height: 7.0,    // 1
    }
}

/// `prefers-reduced-motion: reduce` published by the host — the
/// native stand-in for the CSS `motion-safe:` variant and the
/// `visibleAnimation`/`sidebarListMotion` media-query gates (issue
/// #807). Animated primitives consult [`reduced_motion`] like the
/// upstream CSS does; hosts sample the OS setting and call
/// [`set_reduced_motion`].
static REDUCED_MOTION: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether the host has published a reduced-motion preference.
pub fn reduced_motion() -> bool {
    REDUCED_MOTION.load(std::sync::atomic::Ordering::Relaxed)
}

/// Publish the OS reduce-motion flag (sampled by the host).
pub fn set_reduced_motion(reduced: bool) {
    REDUCED_MOTION.store(reduced, std::sync::atomic::Ordering::Relaxed);
}

/// Canonical motion timings and easings.
pub fn motion() -> Motion {
    Motion {
        duration_fast: Duration::from_millis(120),
        duration_base: Duration::from_millis(200),
        ease_standard: Bezier { x1: 0.2, y1: 0.0, x2: 0.0, y2: 1.0 },
        ease_drawer: Bezier { x1: 0.32, y1: 0.72, x2: 0.0, y2: 1.0 },
    }
}

/// Mono font family for code/terminal-adjacent chrome. The CSS
/// `--font-mono` stack is `ui-monospace, "SF Mono", Menlo, Consolas,
/// "Liberation Mono", monospace`; GPUI takes a single family, so the
/// first platform-available entry is chosen per OS.
pub fn font_mono() -> &'static str {
    if cfg!(target_os = "macos") {
        "SF Mono"
    } else {
        "Consolas"
    }
}

fn bezier_coord(t: f64, p1: f64, p2: f64) -> f64 {
    let u = 1.0 - t;
    3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t
}

fn bezier_deriv(t: f64, p1: f64, p2: f64) -> f64 {
    let u = 1.0 - t;
    3.0 * u * u * p1 + 6.0 * u * t * (p2 - p1) + 3.0 * t * t * (1.0 - p2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_metrics_match_css_rem_values() {
        let m = chrome_metrics();
        assert_eq!(m.control_radius, 8.0);
        assert_eq!(m.sidebar_row_content_inset, 10.0);
        assert_eq!(m.command_content_inset, 16.0);
        assert_eq!(m.workspace_topbar_height, 52.0);
        assert_eq!(m.workspace_titlebar_control_size, 28.0);
        assert_eq!(m.z_sheet, 46);
        assert_eq!(m.scrollbar_width, 6.0);
    }

    #[test]
    fn type_scale_matches_theme_inline() {
        let t = type_scale();
        assert_eq!(t.text_2xs, 11.0);
        assert_eq!(t.text_3xs_line_height, 14.0);
        assert_eq!(t.text_5xs, 7.0);
    }

    #[test]
    fn motion_durations_and_easing_endpoints() {
        let m = motion();
        assert_eq!(m.duration_fast, Duration::from_millis(120));
        assert_eq!(m.duration_base, Duration::from_millis(200));
        for ease in [m.ease_standard, m.ease_drawer] {
            assert_eq!(ease.sample(0.0), 0.0);
            assert_eq!(ease.sample(1.0), 1.0);
        }
    }

    #[test]
    fn cubic_bezier_matches_known_curve() {
        // ease_standard = cubic-bezier(0.2, 0, 0, 1): verify monotonicity
        // and a sane mid-range value.
        let ease = Bezier { x1: 0.2, y1: 0.0, x2: 0.0, y2: 1.0 };
        let mut prev = -1.0f32;
        for i in 0..=20 {
            let y = ease.sample(i as f32 / 20.0);
            assert!(y >= prev, "easing must be monotonic");
            prev = y;
        }
        let mid = ease.sample(0.5);
        assert!(mid > 0.5 && mid < 1.0, "unexpected mid value {mid}");
    }
}
