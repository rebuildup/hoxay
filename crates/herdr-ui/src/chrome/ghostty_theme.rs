//! Ghostty theme resolution — port of `server/ghostty/theme.ts` (issue #35
//! upstream, #807 here).
//!
//! Reads Ghostty's effective color configuration — config file,
//! `theme =` (including `dark:...,light:...` variants), custom theme
//! files and built-in themes shipped inside Ghostty.app — and reduces
//! it to the palette the host needs. Read-only: hoxay never writes
//! Ghostty configuration.
//!
//! Resolution order mirrors Ghostty: theme colors are the base, then
//! explicit keys in the user config (`background`, `foreground`,
//! `palette`, cursor and selection colors) override them.

pub use ghostty_config::*;

use gpui::Hsla;
use terminal_view::style::parse_color;
use ui_kit::tokens::Palette;

// --- palette derivation (`[data-appearance="ghostty"]` remap) -----------

/// `color-mix(in srgb, a wa%, b)` — `wa` of `a` plus the remainder of
/// `b`, interpolated in sRGB (the CSS function the ghostty token block
/// uses throughout). Alpha mixes the same way.
fn mix_srgb(a: Hsla, wa: f32, b: Hsla) -> Hsla {
    let wb = 1.0 - wa;
    let (ar, ag, ab, aa) = {
        let c = a.to_rgb();
        (c.r, c.g, c.b, c.a)
    };
    let (br, bg_, bb, ba) = {
        let c = b.to_rgb();
        (c.r, c.g, c.b, c.a)
    };
    gpui::Rgba {
        r: ar * wa + br * wb,
        g: ag * wa + bg_ * wb,
        b: ab * wa + bb * wb,
        a: aa * wa + ba * wb,
    }
    .into()
}

/// A resolved CSS colour string → `Hsla`; `cell-*` cursor keywords
/// resolve against the surface colours like Ghostty's paint-time
/// resolution (upstream issue #382).
fn css_color(value: Option<&str>, fg: Hsla, bg: Hsla) -> Option<Hsla> {
    let v = value?;
    match v.to_lowercase().as_str() {
        "cell-foreground" => Some(fg),
        "cell-background" => Some(bg),
        _ => parse_color(v),
    }
}

/// `derive_palette` — the `:root[data-appearance="ghostty"]` token
/// remap (`src/index.css`, issue #807). Surface, text, border and
/// hover roles keep the T3 hierarchy; only the color sources change to
/// the resolved Ghostty palette. `base` is the light/dark token set
/// for the palette's resolved mode — every role the ghostty block
/// does not list keeps its base value, matching the CSS cascade.
pub fn derive_palette(base: &Palette, g: &GhosttyPalette) -> Palette {
    let mut p = *base;
    // `resolveDark()` upstream: while ghostty sync is active the
    // palette's resolved mode decides dark/light-conditional roles.
    p.is_dark = matches!(g.mode, GhosttyMode::Dark);
    // `--ghostty-bg`/`--ghostty-fg` fallbacks follow the resolved
    // palette mode (`resolveDark()` upstream).
    let (bg_fallback, fg_fallback) = match g.mode {
        GhosttyMode::Dark => ("#000000", "#f4f4f5"),
        GhosttyMode::Light => ("#fafafa", "#18181b"),
    };
    let bg = parse_color(g.background.as_deref().unwrap_or(bg_fallback))
        .unwrap_or(base.background);
    let fg = parse_color(g.foreground.as_deref().unwrap_or(fg_fallback))
        .unwrap_or(base.foreground);
    // `--ghostty-accent` = palette[12] ?? palette[4] ?? foreground;
    // `--ring` = `var(--ghostty-accent, var(--primary))`.
    let accent = [12usize, 4]
        .iter()
        .find_map(|i| g.palette[*i].as_deref())
        .and_then(parse_color)
        .unwrap_or(fg);

    p.background = bg;
    p.foreground = fg;
    p.card = mix_srgb(bg, 0.96, fg);
    p.card_foreground = fg;
    p.popover = p.card;
    p.popover_foreground = fg;
    p.secondary = mix_srgb(fg, 0.05, bg);
    p.secondary_foreground = fg;
    p.muted = mix_srgb(fg, 0.04, bg);
    p.muted_foreground = mix_srgb(fg, 0.55, bg);
    p.placeholder = p.muted_foreground;
    p.secondary_label = p.muted_foreground;
    p.icon_muted = p.muted_foreground;
    p.accent = mix_srgb(fg, 0.07, bg);
    p.accent_foreground = fg;
    p.message_surface = mix_srgb(bg, 0.90, fg);
    p.message_foreground = fg;
    p.border = mix_srgb(fg, 0.10, bg);
    p.input = mix_srgb(fg, 0.14, bg);
    p.ring = accent;
    p.sidebar = p.card;
    p.sidebar_foreground = fg;
    p.sidebar_muted_foreground = p.muted_foreground;
    p.sidebar_border = p.border;
    p.sidebar_control_surface = p.muted;
    p.sidebar_row_hover = p.accent;
    p.sidebar_row_active = p.accent;
    p.sidebar_row_selected = mix_srgb(fg, 0.12, bg);
    p.sidebar_stage_fade = p.card;
    p.code_background = p.card;
    p.code_foreground = fg;
    p.terminal_background = bg;
    p.terminal_foreground = fg;
    p.terminal_cursor = css_color(g.cursor_color.as_deref(), fg, bg).unwrap_or(fg);
    // `--terminal-selection-background`: `var(--ghostty-selection,
    // color-mix(in srgb, var(--ghostty-fg) 20%, transparent))` — fg at
    // 20% alpha over the surface.
    p.terminal_selection_background = css_color(g.selection_background.as_deref(), fg, bg)
        .unwrap_or_else(|| fg.opacity(0.2));
    // The ANSI 0-15 ramp overrides slot-wise; slots the theme does
    // not set keep the base ramp.
    for (i, slot) in g.palette.iter().enumerate() {
        if let Some(c) = slot.as_deref().and_then(parse_color) {
            p.terminal_ansi[i] = c;
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- derive_palette (`[data-appearance="ghostty"]` remap) -----------

    fn palette_fixture(mode: GhosttyMode) -> GhosttyPalette {
        let mut palette = [None, None, None, None, None, None, None, None, None, None, None, None, None, None, None, None];
        palette[1] = Some("#f38ba8".into());
        palette[4] = Some("#89b4fa".into());
        palette[12] = Some("#f9e2af".into());
        GhosttyPalette {
            background: Some("#1e1e2e".into()),
            foreground: Some("#cdd6f4".into()),
            palette,
            cursor_color: Some("#f5e0dc".into()),
            cursor_text: Some("cell-background".into()),
            selection_background: Some("#45475a".into()),
            selection_foreground: None,
            background_opacity: None,
            background_image: None,
            theme_name: Some("Catppuccin Mocha".into()),
            mode,
        }
    }

    #[test]
    fn derive_palette_maps_the_ghostty_token_block() {
        use ui_kit::tokens;
        let g = palette_fixture(GhosttyMode::Dark);
        let p = derive_palette(&tokens::dark(), &g);
        let bg = parse_color("#1e1e2e").unwrap();
        let fg = parse_color("#cdd6f4").unwrap();
        assert_eq!(p.background, bg);
        assert_eq!(p.foreground, fg);
        assert!(p.is_dark);
        // `--card` = color-mix(bg 96%, fg) — 4% fg over bg.
        let expected_card = mix_srgb(bg, 0.96, fg);
        assert_eq!(p.card, expected_card);
        assert_eq!(p.popover, expected_card);
        assert_eq!(p.sidebar, expected_card);
        // `--border` = color-mix(fg 10%, bg); `--input` = 14%.
        assert_eq!(p.border, mix_srgb(fg, 0.10, bg));
        assert_eq!(p.input, mix_srgb(fg, 0.14, bg));
        // `--muted-foreground` = color-mix(fg 55%, bg).
        assert_eq!(p.muted_foreground, mix_srgb(fg, 0.55, bg));
        assert_eq!(p.placeholder, p.muted_foreground);
        // `--ring` = palette[12] ?? palette[4] ?? foreground.
        assert_eq!(p.ring, parse_color("#f9e2af").unwrap());
        // Terminal roles follow the ghostty colors.
        assert_eq!(p.terminal_background, bg);
        assert_eq!(p.terminal_foreground, fg);
        assert_eq!(p.terminal_cursor, parse_color("#f5e0dc").unwrap());
        assert_eq!(p.terminal_selection_background, parse_color("#45475a").unwrap());
        // ANSI slots override only where the theme sets them.
        assert_eq!(p.terminal_ansi[1], parse_color("#f38ba8").unwrap());
        assert_eq!(p.terminal_ansi[0], tokens::dark().terminal_ansi[0]);
    }

    #[test]
    fn derive_palette_falls_back_through_the_upstream_chain() {
        use ui_kit::tokens;
        let mut g = palette_fixture(GhosttyMode::Light);
        g.palette[12] = None; // accent falls to palette[4]
        g.selection_background = None; // → fg at 20% alpha
        g.cursor_color = None; // → foreground
        let p = derive_palette(&tokens::light(), &g);
        assert!(!p.is_dark);
        assert_eq!(p.ring, parse_color("#89b4fa").unwrap());
        let fg = parse_color("#cdd6f4").unwrap();
        assert_eq!(p.terminal_cursor, fg);
        let sel = p.terminal_selection_background;
        assert!((sel.a - 0.2).abs() < f32::EPSILON);
        assert_eq!(sel.to_rgb().r, fg.to_rgb().r);
    }

    #[test]
    fn derive_palette_uses_mode_fallbacks_when_colors_unset() {
        use ui_kit::tokens;
        let mut g = palette_fixture(GhosttyMode::Dark);
        g.background = None;
        g.foreground = None;
        let p = derive_palette(&tokens::dark(), &g);
        // `--ghostty-bg`/`--ghostty-fg` fallbacks: #000000 / #f4f4f5.
        assert_eq!(p.terminal_background, parse_color("#000000").unwrap());
        assert_eq!(p.terminal_foreground, parse_color("#f4f4f5").unwrap());
        // Untouched roles keep the base palette (the CSS cascade).
        assert_eq!(p.primary, tokens::dark().primary);
        assert_eq!(p.destructive, tokens::dark().destructive);
    }

    #[test]
    fn cursor_text_passes_through_for_the_surface() {
        let g = palette_fixture(GhosttyMode::Dark);
        assert_eq!(cursor_text(Some(&g)).as_deref(), Some("cell-background"));
        assert_eq!(cursor_text(None), None);
    }
}
