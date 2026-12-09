//! T3 design tokens resolved for CPUI (issue #913, program #908).
//!
//! Source of truth: `src/index.css` (`:root` light block, `@variant dark`
//! overrides, `@theme` palette). oklch values were converted to sRGB with
//! the OKLab→sRGB matrices; alpha-suffixed utilities (`/90`, `/32`, `/4`)
//! are resolved against the surface they composite onto. These are the
//! Token axis inputs the #914 evaluator compares against the Web leg —
//! keep names aligned with the CSS custom properties they mirror.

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
        let fg = hex(0xf5f5f5); // neutral-100
        let card = mix(hex(0xffffff), hex(0x0a0a0a), 0.03); // neutral-950 97% + white 3%
        let white3 = mix(hex(0xffffff), bg, 0.03);
        let white4 = mix(hex(0xffffff), bg, 0.04);
        let white8 = mix(hex(0xffffff), bg, 0.08);
        let white11 = mix(hex(0xffffff), bg, 0.11);
        let error = mix(hex(0xffffff), hex(0xfb2c36), 0.10); // white 10% over red-500
        Tokens {
            background: bg,
            foreground: fg,
            card,
            popover: card,
            dropdown_glass: card.alpha(0.836),
            dropdown_glass_border: fg.alpha(0.10),
            primary: hex(0x346bf1), // oklch(0.571 0.21 264)
            primary_foreground: hex(0xffffff),
            secondary: white3,
            secondary_foreground: fg,
            muted: white3,
            muted_foreground: hex(0xa1a1a1), // neutral-400
            accent: white4,
            accent_foreground: fg,
            destructive: error,
            destructive_foreground: hex(0xff6467), // red-400
            destructive_surface: mix(error, bg, 0.16),
            info: hex(0x2b7fff),               // blue-500 (unchanged in dark)
            info_foreground: hex(0x51a2ff),    // blue-400
            success: hex(0x00bc7d),            // emerald-500
            success_foreground: hex(0x00d492), // emerald-400
            warning: hex(0xfe9a00),            // amber-500
            warning_foreground: hex(0xffb900), // amber-400
            warning_surface: mix(hex(0xfe9a00), bg, 0.16),
            border: white8,
            input: white11,
            skeleton: hex(0xa1a1a1).alpha(0.15), // muted-foreground/15
            placeholder: hex(0xa1a1a1),          // --placeholder = muted-foreground
            icon_muted: hex(0xa1a1a1),           // --icon-muted = muted-foreground
            // Sidebar chrome resolves inside `[data-app-sidebar]`, whose
            // dark scope redefines the surface stack to true black so the
            // sidebar matches the canvas tone (index.css:441-463) — not
            // the global `--card` (#111) the rest of the app uses.
            sidebar: bg,                             // scoped --card: #000
            sidebar_foreground: hex(0xf1f3f7),       // scoped --foreground
            sidebar_muted_foreground: hex(0xa3a3a3), // scoped --muted-foreground
            sidebar_control_surface: hex(0x0a0a0a),  // scoped --muted
            // `sidebar_row_selected` backs the active-row fill at call
            // sites, so it carries the scoped `--sidebar-row-active`
            // 11% mix; the 7% `--sidebar-row-selected` state has no
            // CPUI consumer yet.
            sidebar_row_hover: mix(hex(0xf1f3f7), bg, 0.08), // contrast-fg 8%
            sidebar_row_selected: mix(hex(0xf1f3f7), bg, 0.11), // row-active 11%
            sidebar_border: white8,                          // scoped --border = white/8%
            // Global scope (settings modal nav): --sidebar = --card,
            // rows resolve --accent/--muted as alpha-white over card.
            sidebar_global: card,
            sidebar_global_foreground: fg,
            sidebar_global_muted_foreground: hex(0xa1a1a1),
            sidebar_global_control_surface: mix(hex(0xffffff), card, 0.03),
            sidebar_global_row_hover: mix(hex(0xffffff), card, 0.04),
            sidebar_global_row_selected: mix(hex(0xffffff), card, 0.03),
            sidebar_global_border: mix(hex(0xffffff), card, 0.08),
        }
    } else {
        let bg = hex(0xfcfcfc); // zinc-25
        Tokens {
            background: bg,
            foreground: hex(0x18181b), // zinc-900
            card: hex(0xffffff),
            popover: hex(0xffffff),
            dropdown_glass: hex(0xffffff).alpha(0.836),
            dropdown_glass_border: hex(0x18181b).alpha(0.10),
            primary: hex(0x1b4ed8), // oklch(0.488 0.217 264)
            primary_foreground: hex(0xffffff),
            secondary: hex(0xfafafb),            // zinc-50
            secondary_foreground: hex(0x27272a), // zinc-800
            muted: hex(0xfafafb),
            muted_foreground: hex(0x27272a), // zinc-800 (issue #480 contrast fix)
            accent: hex(0xf4f4f5),           // zinc-100
            accent_foreground: hex(0x18181b),
            destructive: hex(0xfb2c36),            // red-500
            destructive_foreground: hex(0xc10007), // red-700
            destructive_surface: mix(hex(0xfb2c36), bg, 0.08),
            info: hex(0x2b7fff),               // blue-500
            info_foreground: hex(0x1447e6),    // blue-700
            success: hex(0x00bc7d),            // emerald-500
            success_foreground: hex(0x007a55), // emerald-700
            warning: hex(0xfe9a00),            // amber-500
            warning_foreground: hex(0xbb4d00), // amber-700
            warning_surface: mix(hex(0xfe9a00), bg, 0.08),
            border: hex(0xe4e4e7),               // zinc-200
            input: hex(0xd4d4d8),                // zinc-300
            skeleton: hex(0x27272a).alpha(0.15), // muted-foreground/15
            placeholder: hex(0x71717a),          // --placeholder = zinc-500
            icon_muted: hex(0x71717a),           // --icon-muted = zinc-500
            sidebar: hex(0xfafafa),              // --sidebar: zinc-50
            sidebar_foreground: hex(0x18181b),   // --foreground
            sidebar_muted_foreground: hex(0x27272a),
            sidebar_control_surface: hex(0xf4f4f5), // zinc-100
            sidebar_row_hover: hex(0xfcfcfc),       // zinc-25
            sidebar_row_selected: hex(0xffffff),    // --sidebar-row-selected: white
            sidebar_border: hex(0xe4e4e7),          // --border: zinc-200
            // Light scope is identical inside and outside
            // `[data-app-sidebar]` (same zinc scale).
            sidebar_global: hex(0xfafafa),
            sidebar_global_foreground: hex(0x18181b),
            sidebar_global_muted_foreground: hex(0x27272a),
            sidebar_global_control_surface: hex(0xf4f4f5),
            sidebar_global_row_hover: hex(0xfcfcfc),
            sidebar_global_row_selected: hex(0xffffff),
            sidebar_global_border: hex(0xe4e4e7),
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
        // --error-surface / --warning-surface are color-mix(X n%,
        // transparent) on the Web leg — emit the equivalent rgba, not
        // the opaque composite the Tokens field stores for painting.
        (
            "destructive_surface",
            t.destructive.alpha(if dark { 0.16 } else { 0.08 }),
        ),
        ("info", t.info),
        ("info_foreground", t.info_foreground),
        ("success", t.success),
        ("success_foreground", t.success_foreground),
        ("warning", t.warning),
        ("warning_foreground", t.warning_foreground),
        (
            "warning_surface",
            t.warning.alpha(if dark { 0.16 } else { 0.08 }),
        ),
        ("border", t.border),
        ("input", t.input),
        ("skeleton", t.muted_foreground.alpha(0.15)),
    ] {
        m.insert(k.to_string(), c(v).into());
    }
    // Dark-theme --alpha(var(--color-white) / N%) utilities are
    // translucent over the backdrop; the Tokens fields store the opaque
    // composite used for painting. Emit the alpha form so the Token
    // axis compares like with like (Web canvas normalization yields
    // rgba(255, 255, 255, N)).
    if dark {
        for (k, a) in [
            ("secondary", 0.03),
            ("muted", 0.03),
            ("accent", 0.04),
            ("border", 0.08),
            ("input", 0.11),
        ] {
            m.insert(k.to_string(), format!("rgba(255, 255, 255, {a})").into());
        }
    }
    // --radius: 0.5rem → 8px at the 16px root size both legs assume.
    m.insert("radius".to_string(), "8px".into());
    serde_json::Value::Object(m)
}
