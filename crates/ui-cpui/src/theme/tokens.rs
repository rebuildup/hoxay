//! Pen design tokens resolved for CPUI (issue #1016, ADR-0043 / #1309).
//!
//! Source of truth: `docs/design/mockups/hoxay-shell.pen` `Variables`
//! (theme axis `mode = [dark, light]`), dispositioned per
//! `docs/design/conformance/pen-token-audit.md`. Where Pen is silent
//! the Electron semantic contract (`src/index.css`) is retained.
//! Pen expresses several roles as alpha colors; the `Tokens` fields
//! store the opaque composite used for painting (alpha resolved over
//! `background`/the role's surface), and `tokens_json` re-emits the
//! alpha form for the #914 Token axis. Keep names aligned with the
//! Pen variable / CSS custom property they mirror.

use cpui::Color;

pub const SPACING_PX: f32 = 4.0;

/// Manifest spacing vocabulary → px. Mirrors the Web runner's
/// `gap-*` mapping in `src/story-runner_main.tsx` (Tailwind 0.25rem
/// base): none=0, xs=4, sm=8, md=16, lg=24, xl=32.
pub fn gap_px(gap: Option<&str>) -> f32 {
    match gap.unwrap_or("md") {
        "none" => 0.0,
        "xs" => SPACING_PX,
        "sm" => SPACING_PX * 2.0,
        "md" => SPACING_PX * 4.0,
        "lg" => SPACING_PX * 6.0,
        "xl" => SPACING_PX * 8.0,
        other => panic!("unknown story gap '{other}'"),
    }
}

/// `--radius` 0.5rem and `--control-radius` 0.5rem → 8px;
/// `rounded-xl` = radius + 4px → 12px; `rounded-full` = 9999px.
pub const RADIUS: f32 = 8.0;
pub const RADIUS_XL: f32 = 12.0;
pub const RADIUS_FULL: f32 = 9999.0;

/// Pen `pane-grid-inset` = 8 — canvas padding around the pane grid
/// (`VkInI` variants, `app-shell-layout.md` §4).
pub const PANE_GRID_INSET_PX: f32 = 8.0;

/// Pen `font-ui` / `font-mono` — CPUI typeface canonical
/// (`pen-canonical.md` §3, ADR-0043).
pub const FONT_UI: &str = "Inter";
pub const FONT_MONO: &str = "JetBrains Mono";

/// The shipped font stacks used for both window paint and terminal metrics.
/// Glyphs outside the bundled faces use the platform fallback chain.
pub fn product_fonts() -> cpui::FontSet {
    use cpui::FontSpec::Bytes;
    let mut fonts = cpui::FontSet::default();
    fonts.ui = vec![Bytes(include_bytes!("fonts/InterVariable.ttf"))];
    fonts.mono = vec![
        Bytes(include_bytes!("fonts/JetBrainsMono-Variable.ttf")),
        Bytes(include_bytes!("fonts/JetBrainsMono-VariableItalic.ttf")),
    ];
    fonts
}

#[cfg(test)]
mod font_tests {
    use super::product_fonts;
    use cpui_render::{Color, Font, FontSystem, Renderer};

    #[test]
    fn packaged_fonts_load_without_a_system_installation() {
        let fonts = product_fonts();
        for face in fonts.ui.iter().chain(&fonts.mono) {
            face.check().expect("embedded Pen font must load");
        }
        let system = FontSystem::new(&fonts).unwrap();
        let ui = Font::ui(20.0);
        let mono = Font::mono(20.0);
        assert!(system.measure(ui, "iii") < system.measure(ui, "WWW"));
        for face in [mono, mono.italic(), mono.bold()] {
            assert!((system.measure(face, "iii") - 36.0).abs() < 0.01);
            assert!((system.measure(face, "WWW") - 36.0).abs() < 0.01);
        }
        assert!(system.measure(ui, "日本語") > 0.0);

        // The primary italic outline is the reference for the renderer's
        // ordinary italic request. Both use the same monospace advance.
        let paint = |fonts: &cpui::FontSet, font| {
            let mut renderer =
                Renderer::offscreen_with(100.0, 40.0, 1.0, Color::hex(0xffffff), fonts).unwrap();
            renderer.draw(|frame| {
                frame.text(font, (10.0, 25.0), "Jet", Color::hex(0), frame.bounds());
            });
            renderer.snapshot().unwrap().pixels.clone()
        };
        let mut reference = fonts.clone();
        reference.mono = vec![fonts.mono[1].clone()];
        let actual = paint(&fonts, mono.italic());
        assert_eq!(actual, paint(&reference, mono));
        assert_ne!(actual, paint(&fonts, mono));
    }
}

/// Resolved T3 tokens for one theme. Field names mirror the CSS custom
/// properties they come from so the #914 Token axis can diff them
/// mechanically.
#[derive(Debug, Clone, Copy)]
pub struct Tokens {
    pub background: Color,
    pub foreground: Color,
    pub card: Color,
    pub popover: Color,
    /// `dropdown-glass` surface — `--popover` composited at the
    /// utility's effective alpha (18% + 82%×`--glass-opacity` 80% =
    /// 83.6%) over whatever is beneath; the backdrop blur/saturate is
    /// unported (#1015).
    pub dropdown_glass: Color,
    /// `dropdown-glass` border — `--contrast-foreground` (= `--foreground`)
    /// at 10%, not the opaque `--border` mix.
    pub dropdown_glass_border: Color,
    /// Pen `border` for glass overlays, retaining alpha over the glass fill.
    pub overlay_border: Color,
    pub primary: Color,
    pub primary_foreground: Color,
    pub secondary: Color,
    pub secondary_foreground: Color,
    pub muted: Color,
    pub muted_foreground: Color,
    pub accent: Color,
    pub accent_foreground: Color,
    pub destructive: Color,
    pub destructive_foreground: Color,
    /// Pen `error` / `error-fg`: the status-red pair used for tinted
    /// error surfaces and status text — distinct from the solid
    /// `destructive` button/badge pair.
    pub error: Color,
    pub error_foreground: Color,
    pub destructive_surface: Color,
    pub info: Color,
    pub info_foreground: Color,
    pub success: Color,
    pub success_foreground: Color,
    pub warning: Color,
    pub warning_foreground: Color,
    pub warning_surface: Color,
    pub border: Color,
    pub input: Color,
    /// Skeleton fill: `bg-muted-foreground/15`.
    pub skeleton: Color,
    /// `--placeholder`: dark = muted-foreground, light = zinc-500.
    pub placeholder: Color,
    /// `--icon-muted`: dark = muted-foreground, light = zinc-500.
    pub icon_muted: Color,
    /// `--sidebar` surface.
    pub sidebar: Color,
    /// `--sidebar-foreground` (= `--foreground`).
    pub sidebar_foreground: Color,
    /// `--sidebar-muted-foreground` (= `--muted-foreground`).
    pub sidebar_muted_foreground: Color,
    /// `--sidebar-control-surface`.
    pub sidebar_control_surface: Color,
    /// `--sidebar-row-hover`.
    pub sidebar_row_hover: Color,
    /// `--sidebar-row-selected`.
    pub sidebar_row_selected: Color,
    /// `--sidebar-border` (= `--border`).
    pub sidebar_border: Color,
    /// Global-scope `--sidebar` surface — the value *outside*
    /// `[data-app-sidebar]` (settings modal nav): dark resolves to
    /// `--card` (#111), not the scoped true-black app sidebar.
    pub sidebar_global: Color,
    /// Global `--sidebar-foreground`.
    pub sidebar_global_foreground: Color,
    /// Global `--sidebar-muted-foreground`.
    pub sidebar_global_muted_foreground: Color,
    /// Global `--sidebar-control-surface`.
    pub sidebar_global_control_surface: Color,
    /// Global `--sidebar-row-hover` (= `--accent`).
    pub sidebar_global_row_hover: Color,
    /// Global `--sidebar-row-selected` (= `--muted`).
    pub sidebar_global_row_selected: Color,
    /// Global `--sidebar-border`.
    pub sidebar_global_border: Color,

    // --- Pen-defined roles with no Electron counterpart (#1016,
    // pen-token-audit.md §2.2). Alpha-form Pen variables are stored
    // as translucent `Color`s — these roles are lines, tints, rings
    // and floating chrome where the alpha is the contract.

    /// `bg-clear` / `sidebar-bg-clear` / `sidebar-muted-clear`:
    /// fully transparent surface variants for floating chrome.
    pub bg_clear: Color,
    pub sidebar_bg_clear: Color,
    pub sidebar_muted_clear: Color,
    /// `card-tint`: card at 40% alpha.
    pub card_tint: Color,
    /// `row-hover-clear`: transparent row-hover variant.
    pub row_hover_clear: Color,
    /// `footer-bg` / `field-bg` / `control-bg`: global surface roles
    /// (`control-bg` also backs `sidebar_control_surface`).
    pub footer_bg: Color,
    pub field_bg: Color,
    pub control_bg: Color,
    /// `sidebar-secondary`: secondary label inside the sidebar scope
    /// (dark #8F8F8F differs from `muted-fg`).
    pub sidebar_secondary: Color,
    /// `hairline`: subtler line than `border`.
    pub hairline: Color,
    /// `line-*`: status-colored hairlines (inputs, badges).
    pub line_error: Color,
    pub line_warning: Color,
    pub line_info: Color,
    pub line_success: Color,
    /// `pane-border` / `pane-border-focused`: pane frame states.
    pub pane_border: Color,
    pub pane_border_focused: Color,
    /// `row-selected` (7%) — the idle selection tone; `row-active`
    /// (11%) already backs `sidebar_row_selected`.
    pub row_selected: Color,
    /// `row-active-ring`: ring around the active row (light only;
    /// transparent in dark).
    pub row_active_ring: Color,
    /// `item-highlight`: highlighted item fill.
    pub item_highlight: Color,
    /// `segment-track` / `segment-active`: segmented-control parts.
    pub segment_track: Color,
    pub segment_active: Color,
    /// `tint-*`: status surface tints (badge/alert fills).
    pub tint_error: Color,
    pub tint_info: Color,
    pub tint_success: Color,
    pub tint_warning: Color,
    /// `raised-*`: elevated surface gradient stops (top→bottom).
    pub raised_top: Color,
    pub raised_bottom: Color,
    /// `raised-hi-*`: highlighted elevation variant.
    pub raised_hi_top: Color,
    pub raised_hi_bottom: Color,
    /// `raised-border` / `raised-highlight` / `raised-shadow`.
    pub raised_border: Color,
    pub raised_highlight: Color,
    pub raised_shadow: Color,
    /// `overlay-shadow` / `scrim`: overlay elevation and dim.
    pub overlay_shadow: Color,
    pub scrim: Color,
    /// `focus-ring` / `focus-halo`: focus indication.
    pub focus_ring: Color,
    pub focus_halo: Color,
    /// `kbd-bg`: keyboard-shortcut chip surface.
    pub kbd_bg: Color,
    /// `scrollbar-thumb` / `thumb-on` / `thumb-off`.
    pub scrollbar_thumb: Color,
    pub thumb_on: Color,
    pub thumb_off: Color,
    /// `agent-claude` / `agent-codex`: agent identity glyph colors
    /// (consumer: agent icon/glyph components, audit §2.2).
    pub agent_claude: Color,
    pub agent_codex: Color,
}

/// Outer shadow depths of Pen's raised materials.
#[derive(Clone, Copy)]
pub(crate) enum Raised {
    Tab,
    ListRow,
    Surface,
    StaleCanvas,
}

impl Raised {
    pub(crate) fn effects(self, style: cpui::Style, tokens: Tokens) -> cpui::Style {
        let (near_blur, far_blur, far_offset) = match self {
            Self::Tab => (1.0, 4.0, 2.0),
            Self::ListRow => (1.0, 8.0, 3.0),
            Self::Surface => (2.0, 16.0, 6.0),
            Self::StaleCanvas => (2.0, 28.0, 10.0),
        };
        style
            .ambient_shadow(far_blur, far_offset, tokens.raised_shadow)
            .shadow(near_blur, 1.0, tokens.raised_shadow)
            .top_inset(1.0, tokens.raised_highlight)
    }

    pub(crate) fn surface(self, style: cpui::Style, tokens: Tokens) -> cpui::Style {
        self.effects(
            style
                .bg_vertical(tokens.raised_top, tokens.raised_bottom)
                .border(1.0, tokens.raised_border),
            tokens,
        )
    }
}

fn hex(v: u32) -> Color {
    Color::hex(v)
}

fn mix(fg: Color, bg: Color, fg_a: f32) -> Color {
    // fg over opaque bg, result opaque.
    let f = fg.a * fg_a;
    let inv = 1.0 - f;
    let c = |a: f32, b: f32| a * f + b * inv;
    Color {
        r: c(fg.r, bg.r),
        g: c(fg.g, bg.g),
        b: c(fg.b, bg.b),
        a: 1.0,
    }
}

pub fn tokens(dark: bool) -> Tokens {
    if dark {
        let bg = hex(0x000000);
        let fg = hex(0xf5f5f5);
        let card = hex(0x0d0d0d); // Pen `card`
        // Pen alpha bytes resolved over `bg` (opaque composite for
        // painting): secondary #FFFFFF08, accent/row-hover #FFFFFF0A,
        // border #FFFFFF14, input #FFFFFF1C, row-active #F1F3F71C.
        let secondary_a = mix(hex(0xffffff), bg, 8.0 / 255.0);
        let accent_a = mix(hex(0xffffff), bg, 10.0 / 255.0);
        let border_a = mix(hex(0xffffff), bg, 20.0 / 255.0);
        let input_a = mix(hex(0xffffff), bg, 28.0 / 255.0);
        let destructive = hex(0xf14646); // Pen `destructive`
        let warning = hex(0xf59e0b); // Pen `warning`
        Tokens {
            background: bg,
            foreground: fg,
            card,
            popover: card,
            // Pen `glass` #0D0D0DE6 = card at 230/255 alpha.
            dropdown_glass: card.alpha(230.0 / 255.0),
            dropdown_glass_border: fg.alpha(0.10),
            overlay_border: hex(0xffffff).alpha(20.0 / 255.0),
            primary: hex(0x346bf1),
            primary_foreground: hex(0xffffff),
            secondary: secondary_a,
            secondary_foreground: fg,
            muted: secondary_a,
            muted_foreground: hex(0xa3a3a3), // Pen `muted-fg`
            accent: accent_a,
            accent_foreground: fg,
            destructive,
            destructive_foreground: hex(0xffffff), // Pen `destructive-fg`
            error: hex(0xef4444),               // Pen `error`
            error_foreground: hex(0xf87171),    // Pen `error-fg`
            // Pen `tint-error` #F1464629 / `tint-warning` #F59E0B29.
            destructive_surface: mix(destructive, bg, 41.0 / 255.0),
            info: hex(0x3b82f6),
            info_foreground: hex(0x60a5fa),
            success: hex(0x10b981),
            success_foreground: hex(0x34d399),
            warning,
            warning_foreground: hex(0xfbbf24),
            warning_surface: mix(warning, bg, 41.0 / 255.0),
            border: border_a,
            input: input_a,
            skeleton: hex(0xa3a3a3).alpha(0.15), // muted-foreground/15
            placeholder: hex(0x71717a),          // Pen `placeholder`
            icon_muted: hex(0xa3a3a3),           // Pen `icon-muted`
            // Sidebar chrome resolves inside `[data-app-sidebar]`, whose
            // dark scope redefines the surface stack to true black so the
            // sidebar matches the canvas tone (index.css:441-463) — not
            // the global `--card` (#111) the rest of the app uses.
            sidebar: bg,                             // Pen `sidebar-bg`: #000
            sidebar_foreground: hex(0xf1f3f7),       // Pen `sidebar-fg`
            sidebar_muted_foreground: hex(0xa3a3a3), // Pen `sidebar-muted`
            sidebar_control_surface: hex(0x131313),  // Pen `control-bg`
            // `sidebar_row_selected` backs the active-row fill at call
            // sites, so it carries the Pen `row-active` 28/255 mix; the
            // 20/255 `row-selected` state has no CPUI consumer yet.
            sidebar_row_hover: accent_a,                          // Pen `row-hover` = #FFFFFF0A
            sidebar_row_selected: mix(hex(0xf1f3f7), bg, 28.0 / 255.0), // Pen `row-active` #F1F3F71C
            sidebar_border: border_a,                                       // Pen `border`
            // Global scope (settings modal nav): --sidebar = --card,
            // rows resolve --accent/--muted as alpha-white over card.
            sidebar_global: card,
            sidebar_global_foreground: fg,
            sidebar_global_muted_foreground: hex(0xa1a1a1),
            sidebar_global_control_surface: mix(hex(0xffffff), card, 0.03),
            sidebar_global_row_hover: mix(hex(0xffffff), card, 0.04),
            sidebar_global_row_selected: mix(hex(0xffffff), card, 0.03),
            sidebar_global_border: mix(hex(0xffffff), card, 0.08),

            // Pen-defined roles (audit §2.2); alpha bytes / 255.
            bg_clear: bg.alpha(0.0),
            sidebar_bg_clear: bg.alpha(0.0),
            sidebar_muted_clear: hex(0xa3a3a3).alpha(0.0),
            card_tint: card.alpha(102.0 / 255.0),
            row_hover_clear: hex(0xffffff).alpha(0.0),
            footer_bg: hex(0x060606),
            field_bg: hex(0x131313),
            control_bg: hex(0x131313),
            sidebar_secondary: hex(0x8f8f8f),
            hairline: hex(0xffffff).alpha(13.0 / 255.0),
            line_error: destructive.alpha(82.0 / 255.0),
            line_warning: warning.alpha(82.0 / 255.0),
            line_info: hex(0x3b82f6).alpha(82.0 / 255.0),
            line_success: hex(0x10b981).alpha(82.0 / 255.0),
            pane_border: hex(0xffffff).alpha(8.0 / 255.0),
            pane_border_focused: fg.alpha(77.0 / 255.0),
            row_selected: hex(0xf1f3f7).alpha(18.0 / 255.0),
            row_active_ring: bg.alpha(0.0),
            item_highlight: hex(0xffffff).alpha(23.0 / 255.0),
            segment_track: hex(0x0b0b0b),
            segment_active: hex(0xffffff).alpha(20.0 / 255.0),
            tint_error: destructive.alpha(41.0 / 255.0),
            tint_info: hex(0x3b82f6).alpha(41.0 / 255.0),
            tint_success: hex(0x10b981).alpha(41.0 / 255.0),
            tint_warning: warning.alpha(41.0 / 255.0),
            raised_top: hex(0x222224),
            raised_bottom: hex(0x151517),
            raised_hi_top: hex(0x343437),
            raised_hi_bottom: hex(0x232325),
            raised_border: hex(0xffffff).alpha(36.0 / 255.0),
            raised_highlight: hex(0xffffff).alpha(38.0 / 255.0),
            raised_shadow: hex(0x000000).alpha(179.0 / 255.0),
            overlay_shadow: hex(0x000000).alpha(102.0 / 255.0),
            scrim: hex(0x000000).alpha(166.0 / 255.0),
            focus_ring: hex(0xffffff).alpha(102.0 / 255.0),
            focus_halo: hex(0xffffff).alpha(31.0 / 255.0),
            kbd_bg: hex(0xffffff).alpha(20.0 / 255.0),
            scrollbar_thumb: hex(0xffffff).alpha(92.0 / 255.0),
            thumb_on: hex(0x000000),
            thumb_off: hex(0xa3a3a3),
            agent_claude: hex(0xd97757),
            agent_codex: hex(0xffffff),
        }
    } else {
        let bg = hex(0xfcfcfc); // Pen `bg` #FCFCFC
        Tokens {
            background: bg,
            foreground: hex(0x18181b), // Pen `fg` #18181B
            card: hex(0xffffff),
            popover: hex(0xffffff),
            // Pen `glass` #FFFFFFF2 = white at 242/255 alpha.
            dropdown_glass: hex(0xffffff).alpha(242.0 / 255.0),
            dropdown_glass_border: hex(0x18181b).alpha(0.10),
            overlay_border: hex(0xe4e4e7),
            primary: hex(0x1b4ed8),
            primary_foreground: hex(0xffffff),
            secondary: hex(0xfafafa), // Pen `secondary` #FAFAFA
            secondary_foreground: hex(0x27272a),
            muted: hex(0xfafafa),
            muted_foreground: hex(0x27272a), // Pen `muted-fg`
            accent: hex(0xf4f4f5),           // Pen `accent` #F4F4F5
            accent_foreground: hex(0x18181b),
            destructive: hex(0xef4444),     // Pen `destructive`
            destructive_foreground: hex(0xffffff), // Pen `destructive-fg`
            error: hex(0xef4444),           // Pen `error`
            error_foreground: hex(0xb91c1c), // Pen `error-fg`
            // Pen `tint-error`/`tint-warning` #EF444414/#F59E0B14.
            destructive_surface: mix(hex(0xef4444), bg, 20.0 / 255.0),
            info: hex(0x3b82f6),
            info_foreground: hex(0x1d4ed8),
            success: hex(0x10b981),
            success_foreground: hex(0x047857),
            warning: hex(0xf59e0b),
            warning_foreground: hex(0xb45309),
            warning_surface: mix(hex(0xf59e0b), bg, 20.0 / 255.0),
            border: hex(0xe4e4e7),               // Pen `border` #E4E4E7
            input: hex(0xd4d4d8),                // Pen `input` #D4D4D8
            skeleton: hex(0x27272a).alpha(0.15), // muted-foreground/15
            placeholder: hex(0x71717a),          // Pen `placeholder`
            icon_muted: hex(0x71717a),           // Pen `icon-muted`
            sidebar: hex(0xfafafa),              // Pen `sidebar-bg` #FAFAFA
            sidebar_foreground: hex(0x18181b),   // Pen `sidebar-fg`
            sidebar_muted_foreground: hex(0x27272a), // Pen `sidebar-muted`
            sidebar_control_surface: hex(0xffffff), // Pen `control-bg` #FFFFFF
            sidebar_row_hover: hex(0xfcfcfc),       // Pen `row-hover` #FCFCFC
            sidebar_row_selected: hex(0xffffff),    // Pen `row-active` #FFFFFF
            sidebar_border: hex(0xe4e4e7),          // Pen `border`
            // Light scope is identical inside and outside
            // `[data-app-sidebar]` (same zinc scale).
            sidebar_global: hex(0xfafafa),
            sidebar_global_foreground: hex(0x18181b),
            sidebar_global_muted_foreground: hex(0x27272a),
            sidebar_global_control_surface: hex(0xf4f4f5),
            sidebar_global_row_hover: hex(0xfcfcfc),
            sidebar_global_row_selected: hex(0xffffff),
            sidebar_global_border: hex(0xe4e4e7),

            // Pen-defined roles (audit §2.2); alpha bytes / 255.
            bg_clear: bg.alpha(0.0),
            sidebar_bg_clear: hex(0xfafafa).alpha(0.0),
            sidebar_muted_clear: hex(0x27272a).alpha(0.0),
            card_tint: hex(0xffffff).alpha(102.0 / 255.0),
            row_hover_clear: hex(0xfcfcfc).alpha(0.0),
            footer_bg: hex(0xfdfdfd),
            field_bg: hex(0xfcfcfc),
            control_bg: hex(0xffffff),
            sidebar_secondary: hex(0x27272a),
            hairline: hex(0xe4e4e7).alpha(153.0 / 255.0),
            line_error: hex(0xef4444).alpha(82.0 / 255.0),
            line_warning: hex(0xf59e0b).alpha(82.0 / 255.0),
            line_info: hex(0x3b82f6).alpha(82.0 / 255.0),
            line_success: hex(0x10b981).alpha(82.0 / 255.0),
            pane_border: hex(0xe4e4e7).alpha(102.0 / 255.0),
            pane_border_focused: hex(0x18181b).alpha(38.0 / 255.0),
            row_selected: hex(0xffffff),
            row_active_ring: hex(0xe4e4e7).alpha(179.0 / 255.0),
            item_highlight: hex(0xf4f4f5),
            segment_track: hex(0xe9e9ea),
            segment_active: hex(0xfcfcfc),
            tint_error: hex(0xef4444).alpha(20.0 / 255.0),
            tint_info: hex(0x3b82f6).alpha(20.0 / 255.0),
            tint_success: hex(0x10b981).alpha(20.0 / 255.0),
            tint_warning: hex(0xf59e0b).alpha(20.0 / 255.0),
            raised_top: hex(0xffffff),
            raised_bottom: hex(0xf3f3f4),
            raised_hi_top: hex(0xffffff),
            raised_hi_bottom: hex(0xececee),
            raised_border: hex(0x000000).alpha(28.0 / 255.0),
            raised_highlight: hex(0xffffff),
            raised_shadow: hex(0x000000).alpha(38.0 / 255.0),
            overlay_shadow: hex(0x000000).alpha(38.0 / 255.0),
            scrim: hex(0x000000).alpha(128.0 / 255.0),
            focus_ring: hex(0x18181b).alpha(102.0 / 255.0),
            focus_halo: hex(0x18181b).alpha(20.0 / 255.0),
            kbd_bg: hex(0x18181b).alpha(18.0 / 255.0),
            scrollbar_thumb: hex(0x000000).alpha(64.0 / 255.0),
            thumb_on: hex(0xfcfcfc),
            thumb_off: hex(0xfcfcfc),
            agent_claude: hex(0xd97757),
            agent_codex: hex(0x000000),
        }
    }
}

/// Serialize the resolved tokens for one theme as the canonical
/// `herdr-t3/token-map` the #914 Token axis compares against the Web
/// leg's canvas-normalized CSS custom properties. Keys mirror the CSS
/// custom property names (`--` stripped, `-` → `_` where the Rust field
/// already uses underscores); values are `#rrggbb` or `rgba(r, g, b, a)`
/// — the same normalization `canvas.fillStyle` produces on the Web leg.
pub fn tokens_json(dark: bool) -> serde_json::Value {
    let t = tokens(dark);
    let c = |col: Color| -> String {
        let chan = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        if col.a >= 0.999 {
            format!("#{:02x}{:02x}{:02x}", chan(col.r), chan(col.g), chan(col.b))
        } else {
            format!(
                "rgba({}, {}, {}, {:.3})",
                chan(col.r),
                chan(col.g),
                chan(col.b),
                col.a
            )
        }
    };
    let mut m = serde_json::Map::new();
    for (k, v) in [
        ("background", t.background),
        ("foreground", t.foreground),
        ("card", t.card),
        ("popover", t.popover),
        ("primary", t.primary),
        ("primary_foreground", t.primary_foreground),
        ("secondary", t.secondary),
        ("secondary_foreground", t.secondary_foreground),
        ("muted", t.muted),
        ("muted_foreground", t.muted_foreground),
        ("accent", t.accent),
        ("accent_foreground", t.accent_foreground),
        ("destructive", t.destructive),
        ("destructive_foreground", t.destructive_foreground),
        ("error", t.error),
        ("error_foreground", t.error_foreground),
        // --error-surface / --warning-surface are color-mix(X n%,
        // transparent) on the Web leg — emit the equivalent rgba, not
        // the opaque composite the Tokens field stores for painting.
        // Pen `tint-error`/`tint-warning` alpha bytes: 0x29 dark,
        // 0x14 light.
        (
            "destructive_surface",
            t.destructive.alpha(if dark { 41.0 / 255.0 } else { 20.0 / 255.0 }),
        ),
        ("info", t.info),
        ("info_foreground", t.info_foreground),
        ("success", t.success),
        ("success_foreground", t.success_foreground),
        ("warning", t.warning),
        ("warning_foreground", t.warning_foreground),
        (
            "warning_surface",
            t.warning.alpha(if dark { 41.0 / 255.0 } else { 20.0 / 255.0 }),
        ),
        ("border", t.border),
        ("input", t.input),
        ("skeleton", t.muted_foreground.alpha(0.15)),
        // Pen-defined roles (audit §2.2) — no Electron CSS counterpart;
        // emitted so a future Pen-bound token axis can compare them.
        ("bg_clear", t.bg_clear),
        ("card_tint", t.card_tint),
        ("sidebar_bg_clear", t.sidebar_bg_clear),
        ("sidebar_muted_clear", t.sidebar_muted_clear),
        ("sidebar_secondary", t.sidebar_secondary),
        ("row_hover_clear", t.row_hover_clear),
        ("row_selected", t.row_selected),
        ("row_active_ring", t.row_active_ring),
        ("item_highlight", t.item_highlight),
        ("footer_bg", t.footer_bg),
        ("field_bg", t.field_bg),
        ("control_bg", t.control_bg),
        ("hairline", t.hairline),
        ("line_error", t.line_error),
        ("line_warning", t.line_warning),
        ("line_info", t.line_info),
        ("line_success", t.line_success),
        ("pane_border", t.pane_border),
        ("pane_border_focused", t.pane_border_focused),
        ("segment_track", t.segment_track),
        ("segment_active", t.segment_active),
        ("tint_error", t.tint_error),
        ("tint_info", t.tint_info),
        ("tint_success", t.tint_success),
        ("tint_warning", t.tint_warning),
        ("raised_top", t.raised_top),
        ("raised_bottom", t.raised_bottom),
        ("raised_hi_top", t.raised_hi_top),
        ("raised_hi_bottom", t.raised_hi_bottom),
        ("raised_border", t.raised_border),
        ("raised_highlight", t.raised_highlight),
        ("raised_shadow", t.raised_shadow),
        ("overlay_shadow", t.overlay_shadow),
        ("scrim", t.scrim),
        ("focus_ring", t.focus_ring),
        ("focus_halo", t.focus_halo),
        ("kbd_bg", t.kbd_bg),
        ("scrollbar_thumb", t.scrollbar_thumb),
        ("thumb_on", t.thumb_on),
        ("thumb_off", t.thumb_off),
        ("agent_claude", t.agent_claude),
        ("agent_codex", t.agent_codex),
    ] {
        m.insert(k.to_string(), c(v).into());
    }
    // Dark-theme alpha-suffixed Pen variables are translucent over the
    // backdrop; the Tokens fields store the opaque composite used for
    // painting. Emit the alpha form so the Token axis compares like
    // with like (alpha byte / 255).
    if dark {
        for (k, a) in [
            ("secondary", 8.0 / 255.0),
            ("muted", 8.0 / 255.0),
            ("accent", 10.0 / 255.0),
            ("border", 20.0 / 255.0),
            ("input", 28.0 / 255.0),
        ] {
            m.insert(k.to_string(), format!("rgba(255, 255, 255, {:.4})", a).into());
        }
    }
    // --radius: 0.5rem → 8px at the 16px root size both legs assume.
    m.insert("radius".to_string(), "8px".into());
    // Pen `pane-grid-inset` (numeric variable, px).
    m.insert("pane_grid_inset".to_string(), "8px".into());
    serde_json::Value::Object(m)
}

#[cfg(test)]
mod raised_tests {
    use super::{product_fonts, tokens, Raised};
    use cpui::{App, Color, Context, Offscreen, Style, Ui};

    struct RaisedPanel(Style);

    impl App for RaisedPanel {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.stack()
                .w_fill()
                .h_fill()
                .bg(Color::hex(0x909090))
                .children(|ui| {
                    ui.container(self.0).children(|_| {});
                });
        }
    }

    #[test]
    fn raised_surface_paints_each_effect_in_both_themes_and_scales() {
        for dark in [true, false] {
            for scale in [1.0, 2.0] {
                let mut target = Offscreen::with_fonts(120.0, 92.0, scale, &product_fonts()).unwrap();
                let mut context = Context::new(crate::story_app::cpui_theme(dark));
                let style = Raised::Surface.surface(
                    Style::column().w(72.0).h(32.0).offset(24.0, 20.0).rounded(12.0),
                    tokens(dark),
                );
                let mut panel = RaisedPanel(style);
                context.frame(&mut target, &mut panel);
                let full = target.snapshot().pixels.to_vec();
                assert_ne!(style.background, style.background_end);

                let mut without_short_shadow = style;
                without_short_shadow.shadow = None;
                let mut without_long_shadow = style;
                without_long_shadow.ambient_shadow = None;
                let mut without_highlight = style;
                without_highlight.top_inset = None;
                for (effect, candidate) in [
                    ("short shadow", without_short_shadow),
                    ("long shadow", without_long_shadow),
                    ("highlight", without_highlight),
                ] {
                    panel.0 = candidate;
                    context.frame(&mut target, &mut panel);
                    let partial = target.snapshot().pixels.to_vec();
                    assert_ne!(partial, full, "missing {effect}: dark={dark}, scale={scale}");
                    target.invalidate();
                    context.frame(&mut target, &mut panel);
                    assert_eq!(target.snapshot().pixels, partial, "damage for {effect}");
                    panel.0 = style;
                    context.frame(&mut target, &mut panel);
                    assert_eq!(target.snapshot().pixels, full, "restoring {effect}");
                }
            }
        }
    }
}
