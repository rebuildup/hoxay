//! Semantic color tokens for the GPUI design system (issue #322).
//!
//! Roles mirror `src/index.css` `:root` / `@variant dark` — the contract
//! (`ui-shell@1`, #238) asserts *roles*, not literal values; visual
//! fidelity is reviewed separately. `color-mix` composites are resolved
//! to concrete colors here once, at the token boundary.

use gpui::{rgb, Hsla};

/// Resolved palette for one color scheme. Field names match the CSS
/// custom properties they replace (`--background` -> `background`).
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub background: Hsla,
    pub foreground: Hsla,
    pub card: Hsla,
    pub card_foreground: Hsla,
    pub popover: Hsla,
    pub popover_foreground: Hsla,
    pub primary: Hsla,
    pub primary_foreground: Hsla,
    pub secondary: Hsla,
    pub secondary_foreground: Hsla,
    pub muted: Hsla,
    pub muted_foreground: Hsla,
    pub accent: Hsla,
    pub accent_foreground: Hsla,
    pub destructive: Hsla,
    pub destructive_foreground: Hsla,
    pub border: Hsla,
    pub input: Hsla,
    pub ring: Hsla,
    pub sidebar: Hsla,
    pub sidebar_foreground: Hsla,
    pub sidebar_muted_foreground: Hsla,
    pub sidebar_row_hover: Hsla,
    pub sidebar_row_active: Hsla,
    pub sidebar_row_selected: Hsla,
    pub sidebar_border: Hsla,
    pub code_background: Hsla,
    pub code_foreground: Hsla,
    pub terminal_background: Hsla,
    pub terminal_foreground: Hsla,
    pub terminal_cursor: Hsla,
    pub terminal_selection_background: Hsla,
    /// The 16-slot ANSI colour ramp for terminal surfaces (issue #644).
    /// Ports the non-Ghostty fallback ramps `getTerminalSurfaceColors`
    /// uses in `src/lib/prefs/theme.ts`: `FALLBACK_ANSI` (xterm.js hues,
    /// dark) for the dark scheme and `FALLBACK_ANSI_LIGHT` (same hues
    /// re-leveled for a light background, issue #480) for light.
    /// Index 0-7 normal, 8-15 bright — the order `SurfaceColors.ansi`
    /// and `paletteColor` expect.
    pub terminal_ansi: [Hsla; 16],
    pub success: Hsla,
    pub success_foreground: Hsla,
    pub warning: Hsla,
    pub warning_foreground: Hsla,
    pub info: Hsla,
    pub info_foreground: Hsla,
    /// Modal/palette scrim behind dialogs, sheets, and command overlays.
    /// Ports `dialog-backdrop` (`src/index.css`): `background` at 60%
    /// alpha in light, 64% in dark (`color-mix(in srgb, var(--background)
    /// N%, transparent)`). Previously app_view hardcoded a black
    /// `rgba(0x00000055/66)` scrim in both themes — wrong hue in light
    /// mode and inconsistent alpha across overlay kinds (issue #534).
    pub overlay_scrim: Hsla,
    /// `--placeholder` — input placeholder text (zinc-500 both schemes).
    pub placeholder: Hsla,
    /// `--secondary-label` — de-emphasized metadata labels; aliases
    /// muted-foreground globally, `#8f8f8f` inside the sidebar scope.
    pub secondary_label: Hsla,
    /// `--icon-muted` — decorative icon tint (zinc-500 both schemes).
    pub icon_muted: Hsla,
    /// `--message-surface` / `-foreground` / `-action*` — inline message
    /// (notice/banner) surface family.
    pub message_surface: Hsla,
    pub message_foreground: Hsla,
    pub message_action: Hsla,
    pub message_action_foreground: Hsla,
    pub message_action_hover: Hsla,
    /// `--error*` family — `destructive` aliases these; both fields are
    /// kept so callers can pick the name matching their context.
    pub error: Hsla,
    pub error_foreground: Hsla,
    pub error_surface: Hsla,
    /// `--tool-error-icon` — tool-call error glyph (lighter red in dark).
    pub tool_error_icon: Hsla,
    /// `--warning-surface` — tinted warning banner background.
    pub warning_surface: Hsla,
    /// `--update*` — update-available accent (= primary; foreground is
    /// blue-400 in dark).
    pub update: Hsla,
    pub update_foreground: Hsla,
    /// `--guest*` — guest/unknown-identity surface family (fuchsia).
    pub guest: Hsla,
    pub guest_foreground: Hsla,
    pub guest_surface: Hsla,
    /// `--surface-raised` — subtly raised chrome surface (card at 20%
    /// alpha in light, opaque `#111111` in dark).
    pub surface_raised: Hsla,
    /// `[data-app-sidebar]` scoped roles that diverge from the global
    /// palette (issue #804 audit, `docs/design/conformance/ui-kit-token-audit.md`).
    pub sidebar_control_surface: Hsla,
    pub sidebar_stage_fade: Hsla,
    pub sidebar_secondary_label: Hsla,
    pub sidebar_icon_color: Hsla,
    /// `--app-scrollbar-thumb(-hover)` — thin scrollbar paint.
    pub app_scrollbar_thumb: Hsla,
    pub app_scrollbar_thumb_hover: Hsla,
    /// Which scheme this palette resolved — primitives need it for
    /// rules that only exist under `@variant dark` (e.g. the default
    /// alert's `dark:bg-input/32`).
    pub is_dark: bool,
}

fn hx(v: u32) -> Hsla {
    rgb(v).into()
}

/// Alpha-blended helper for the `--alpha(white / N%)` dark tokens.
fn alpha_white(pct: f32) -> Hsla {
    gpui::hsla(0.0, 0.0, 1.0, pct)
}

/// `color-mix(in srgb, <color> N%, transparent)` — keep the color, set
/// the alpha (sufficient for opaque token colors like `--background`).
fn with_alpha(c: Hsla, a: f32) -> Hsla {
    Hsla { a, ..c }
}

/// Light scheme — `:root` values. Zinc/oklch literals are approximated
/// with the closest sRGB hex; roles are what the contract pins.
pub fn light() -> Palette {
    let primary = hx(0x1b4ed8); // oklch(0.488 0.217 264)
    let background = hx(0xfcfcfc); // zinc-25 oklch(99.2%)
    Palette {
        background,
        foreground: hx(0x18181b),       // zinc-900
        card: hx(0xffffff),
        card_foreground: hx(0x18181b),
        popover: hx(0xffffff),
        popover_foreground: hx(0x18181b),
        primary,
        primary_foreground: hx(0xffffff),
        secondary: hx(0xfafafa),        // zinc-50
        secondary_foreground: hx(0x27272a), // zinc-800
        muted: hx(0xfafafa),
        muted_foreground: hx(0x27272a), // zinc-800
        accent: hx(0xf4f4f5),           // zinc-100
        accent_foreground: hx(0x18181b),
        destructive: hx(0xef4444),      // red-500 (= --error)
        destructive_foreground: hx(0xb91c1c), // red-700
        border: hx(0xe4e4e7),           // zinc-200
        input: hx(0xd4d4d8),            // zinc-300
        ring: primary,
        sidebar: hx(0xfafafa),
        sidebar_foreground: hx(0x18181b),
        sidebar_muted_foreground: hx(0x27272a),
        sidebar_row_hover: background,  // zinc-25
        sidebar_row_active: hx(0xffffff),
        sidebar_row_selected: hx(0xffffff),
        sidebar_border: hx(0xe4e4e7),
        code_background: hx(0xffffff),  // mix(card 90%, background)
        code_foreground: hx(0x18181b),
        terminal_background: background,
        terminal_foreground: hx(0x18181b),
        terminal_cursor: hx(0x26384e),
        terminal_selection_background: with_alpha(hx(0x253f63), 0.20),
        // `FALLBACK_ANSI_LIGHT` (src/lib/prefs/theme.ts, issue #480).
        terminal_ansi: [
            hx(0x2e3436), hx(0xcc0000), hx(0x4e9a06), hx(0xa08000),
            hx(0x3465a4), hx(0x75507b), hx(0x06989a), hx(0x767676),
            hx(0x888a85), hx(0xef2929), hx(0x3e7c00), hx(0x967000),
            hx(0x4a7ab5), hx(0x8a5a91), hx(0x0a7d7d), hx(0x555753),
        ],
        success: hx(0x10b981),          // emerald-500
        success_foreground: hx(0x047857), // emerald-700
        warning: hx(0xf59e0b),          // amber-500
        warning_foreground: hx(0xb45309), // amber-700
        info: hx(0x3b82f6),             // blue-500
        info_foreground: hx(0x1d4ed8),  // blue-700
        overlay_scrim: with_alpha(background, 0.60),
        placeholder: hx(0x71717a),      // zinc-500
        secondary_label: hx(0x27272a),  // = muted-foreground
        icon_muted: hx(0x71717a),
        message_surface: hx(0xebebed),  // mix(zinc-200 55%, zinc-100)
        message_foreground: hx(0x18181b),
        message_action: primary,
        message_action_foreground: hx(0xffffff),
        message_action_hover: hx(0x325fdc), // mix(primary 90%, background)
        error: hx(0xef4444),
        error_foreground: hx(0xb91c1c),
        error_surface: with_alpha(hx(0xef4444), 0.08),
        tool_error_icon: hx(0xef4444),
        warning_surface: with_alpha(hx(0xf59e0b), 0.08),
        update: primary,
        update_foreground: primary,
        guest: hx(0xd946ef),            // fuchsia-500
        guest_foreground: hx(0xc026d3), // fuchsia-600
        guest_surface: hx(0xe8d4ed),    // mix(guest 14%, message-surface)
        surface_raised: with_alpha(hx(0xffffff), 0.20),
        sidebar_control_surface: hx(0xf4f4f5), // zinc-100
        sidebar_stage_fade: hx(0xfafafa),      // = sidebar
        sidebar_secondary_label: hx(0x27272a),
        sidebar_icon_color: hx(0x474749), // mix(sidebar-muted-fg 85%, sidebar)
        app_scrollbar_thumb: hx(0xd9d9d9),
        app_scrollbar_thumb_hover: hx(0xbfbfbf),
        is_dark: false,
    }
}

/// Dark scheme — `@variant dark` values; alpha-white composites are
/// expressed directly as hsla.
pub fn dark() -> Palette {
    let card = hx(0x111111); // mix(neutral-950 97%, white) — opaque
    let primary = hx(0x346bf1); // oklch(0.571 0.21 264)
    let sidebar_fg = hx(0xf1f3f7); // [data-app-sidebar] dark foreground
    Palette {
        background: hx(0x000000),
        foreground: hx(0xf5f5f5),       // neutral-100
        card,
        card_foreground: hx(0xf5f5f5),
        popover: card,
        popover_foreground: hx(0xf5f5f5),
        primary,
        primary_foreground: hx(0xffffff),
        secondary: alpha_white(0.03),
        secondary_foreground: hx(0xf5f5f5),
        muted: alpha_white(0.03),
        muted_foreground: hx(0xa3a3a3), // neutral-400
        accent: alpha_white(0.04),
        accent_foreground: hx(0xf5f5f5),
        destructive: hx(0xf15757),      // mix(red-500 90%, white) (= --error)
        destructive_foreground: hx(0xf87171), // red-400
        border: alpha_white(0.08),
        input: alpha_white(0.11),
        ring: primary,
        sidebar: hx(0x000000),          // [data-app-sidebar] dark: card = #000
        sidebar_foreground: sidebar_fg,
        sidebar_muted_foreground: hx(0xa3a3a3),
        sidebar_row_hover: with_alpha(sidebar_fg, 0.08),
        sidebar_row_active: with_alpha(sidebar_fg, 0.11),
        sidebar_row_selected: with_alpha(sidebar_fg, 0.07),
        sidebar_border: alpha_white(0.08),
        code_background: card,
        code_foreground: hx(0xf5f5f5),
        terminal_background: hx(0x000000),
        terminal_foreground: hx(0xf5f5f5),
        terminal_cursor: hx(0xb4cbff),
        terminal_selection_background: with_alpha(hx(0xb4cbff), 0.25),
        // `FALLBACK_ANSI` (src/lib/prefs/theme.ts) — the xterm.js default hues.
        terminal_ansi: [
            hx(0x2e3436), hx(0xcc0000), hx(0x4e9a06), hx(0xc4a000),
            hx(0x3465a4), hx(0x75507b), hx(0x06989a), hx(0xd3d7cf),
            hx(0x555753), hx(0xef2929), hx(0x8ae234), hx(0xfce94f),
            hx(0x729fcf), hx(0xad7fa8), hx(0x34e2e2), hx(0xeeeeec),
        ],
        success: hx(0x10b981),
        success_foreground: hx(0x34d399), // emerald-400
        warning: hx(0xf59e0b),
        warning_foreground: hx(0xfbbf24), // amber-400
        info: hx(0x3b82f6),
        info_foreground: hx(0x60a5fa),  // blue-400
        overlay_scrim: with_alpha(hx(0x000000), 0.64),
        placeholder: hx(0x71717a),      // zinc-500 (not overridden in dark)
        secondary_label: hx(0xa3a3a3),  // = muted-foreground
        icon_muted: hx(0x71717a),
        message_surface: hx(0x1e1e1e),  // mix(neutral-950 92%, white)
        message_foreground: hx(0xf5f5f5),
        message_action: primary,
        message_action_foreground: hx(0xffffff),
        message_action_hover: hx(0x2f60d9), // mix(primary 90%, background)
        error: hx(0xf15757),
        error_foreground: hx(0xf87171),
        error_surface: with_alpha(hx(0xf15757), 0.16),
        tool_error_icon: hx(0xfca5a5),
        warning_surface: with_alpha(hx(0xf59e0b), 0.16),
        update: primary,
        update_foreground: hx(0x60a5fa), // blue-400
        guest: hx(0xd946ef),
        guest_foreground: hx(0xf0abfc), // fuchsia-300
        guest_surface: hx(0x38243b),    // mix(guest 14%, message-surface)
        surface_raised: hx(0x111111),
        sidebar_control_surface: hx(0x0a0a0a), // sidebar-scoped --muted
        sidebar_stage_fade: hx(0x000000),      // = sidebar card
        sidebar_secondary_label: hx(0x8f8f8f), // explicit in dark sidebar scope
        sidebar_icon_color: hx(0x8b8b8b), // mix(#a3a3a3 85%, #000)
        app_scrollbar_thumb: alpha_white(0.36),
        app_scrollbar_thumb_hover: alpha_white(0.45),
        is_dark: true,
    }
}

impl Palette {
    /// Palette for the mobile sidebar sheet. Electron portals
    /// `SheetPopup` outside `[data-app-sidebar]`, so the `sidebar-*`
    /// roles inside it resolve against the global `:root` scope rather
    /// than the docked sidebar's true-black card. The light scope is
    /// identical in both places; dark swaps the scoped foreground-mix
    /// row states for the global `--accent`/`--muted` alpha-white
    /// tokens and `#000` for the global `--card` `#111111`.
    pub fn sheet_sidebar(&self) -> Palette {
        if !self.is_dark {
            return *self;
        }
        let mut p = *self;
        p.sidebar = self.card;
        p.sidebar_foreground = self.foreground;
        p.sidebar_muted_foreground = self.muted_foreground;
        p.sidebar_row_hover = self.accent;
        p.sidebar_row_active = self.accent;
        p.sidebar_row_selected = self.muted;
        p.sidebar_control_surface = self.muted;
        p.sidebar_stage_fade = self.card;
        p.sidebar_secondary_label = self.muted_foreground;
        // `--sidebar-icon-color`: mix(sidebar-muted-fg 85%, sidebar)
        // against the global `#111111` sheet surface.
        p.sidebar_icon_color = hx(0x8d8d8d);
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `dialog-backdrop` contract (src/index.css): scrim is `background`
    /// at 60% alpha in light, 64% in dark — never a hardcoded black.
    #[test]
    fn overlay_scrim_matches_dialog_backdrop_contract() {
        let light = light();
        assert!((light.overlay_scrim.a - 0.60).abs() < f32::EPSILON);
        assert_eq!(light.overlay_scrim.h, light.background.h);
        assert_eq!(light.overlay_scrim.s, light.background.s);
        assert_eq!(light.overlay_scrim.l, light.background.l);

        let dark = dark();
        assert!((dark.overlay_scrim.a - 0.64).abs() < f32::EPSILON);
        assert_eq!(dark.overlay_scrim.h, dark.background.h);
        assert_eq!(dark.overlay_scrim.s, dark.background.s);
        assert_eq!(dark.overlay_scrim.l, dark.background.l);
    }

    /// `rgb(37 63 99 / 20%)` light / `rgb(180 203 255 / 25%)` dark —
    /// the selection wash is translucent, not an opaque fill.
    #[test]
    fn terminal_selection_is_translucent() {
        assert!((light().terminal_selection_background.a - 0.20).abs() < f32::EPSILON);
        assert!((dark().terminal_selection_background.a - 0.25).abs() < f32::EPSILON);
    }

    /// `[data-app-sidebar]` dark rows are foreground-mix alphas, and the
    /// scoped secondary label is the explicit `#8f8f8f`, not the global
    /// muted-foreground (issue #804 audit).
    #[test]
    fn dark_sidebar_scope_matches_data_app_sidebar() {
        let p = dark();
        assert_eq!(p.sidebar, hx(0x000000));
        assert_eq!(p.sidebar_foreground, hx(0xf1f3f7));
        assert!((p.sidebar_row_hover.a - 0.08).abs() < f32::EPSILON);
        assert!((p.sidebar_row_active.a - 0.11).abs() < f32::EPSILON);
        assert!((p.sidebar_row_selected.a - 0.07).abs() < f32::EPSILON);
        assert_eq!(p.sidebar_secondary_label, hx(0x8f8f8f));
        assert_eq!(p.sidebar_control_surface, hx(0x0a0a0a));
    }

    /// The portaled mobile sheet resolves `sidebar-*` in the global
    /// scope: dark `--sidebar` is `--card` `#111111` (not `#000`), row
    /// states are the global `--accent`/`--muted` alphas, and the scoped
    /// `#8f8f8f` secondary label falls back to muted-foreground. Light
    /// is identical in both scopes (issue #809 `29-narrow-sheet`).
    #[test]
    fn sheet_sidebar_uses_global_scope_tokens() {
        let scoped = dark();
        let sheet = scoped.sheet_sidebar();
        assert_eq!(sheet.sidebar, hx(0x111111));
        assert_eq!(sheet.sidebar_foreground, hx(0xf5f5f5));
        assert_eq!(sheet.sidebar_row_hover, sheet.accent);
        assert_eq!(sheet.sidebar_row_active, sheet.accent);
        assert_eq!(sheet.sidebar_row_selected, sheet.muted);
        assert_eq!(sheet.sidebar_control_surface, sheet.muted);
        assert_eq!(sheet.sidebar_stage_fade, sheet.card);
        assert_eq!(sheet.sidebar_secondary_label, sheet.muted_foreground);
        assert_eq!(sheet.sidebar_icon_color, hx(0x8d8d8d));
        // Non-sidebar roles are untouched.
        assert_eq!(sheet.background, scoped.background);
        assert_eq!(sheet.foreground, scoped.foreground);

        let light = light();
        assert_eq!(light.sheet_sidebar().sidebar, light.sidebar);
    }

    /// `color-mix(... N%, transparent)` surfaces keep the hue and carry
    /// the CSS alpha (8% light / 16% dark).
    #[test]
    fn tinted_surfaces_carry_scheme_alpha() {
        let light = light();
        assert!((light.error_surface.a - 0.08).abs() < f32::EPSILON);
        assert!((light.warning_surface.a - 0.08).abs() < f32::EPSILON);
        let dark = dark();
        assert!((dark.error_surface.a - 0.16).abs() < f32::EPSILON);
        assert!((dark.warning_surface.a - 0.16).abs() < f32::EPSILON);
        assert_eq!(dark.error_surface.h, dark.error.h);
    }
}
