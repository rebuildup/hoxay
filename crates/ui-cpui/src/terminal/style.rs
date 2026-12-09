//! CSS colour / font-string parsing for `PaintOp` payloads — the CPUI
//! counterpart of `crates/terminal-view/src/style.rs`. The scene emits
//! the same strings on every runtime; only the target colour/font types
//! differ (`cpui::Color`/`cpui::Font` here, `gpui` types there).

use cpui::{Color, Font, FontKind, FontWeight};

/// Parse a CSS colour string into [`Color`]. Supports `#rgb`, `#rgba`,
/// `#rrggbb`, `#rrggbbaa`, `rgb()`/`rgba()` (comma or space separated,
/// `none`/`%` components) and `transparent`. Returns `None` for anything
/// else — the painter then skips the op's colour, matching the GPUI
/// painter's documented gap.
pub fn parse_color(input: &str) -> Option<Color> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix('#') {
        return parse_hex(rest);
    }
    let lower = s.to_ascii_lowercase();
    if lower == "transparent" {
        return Some(Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        });
    }
    if let Some(inner) = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))
    {
        let inner = inner.strip_suffix(')')?;
        return parse_rgb_components(inner);
    }
    None
}

fn parse_hex(hex: &str) -> Option<Color> {
    let v = u32::from_str_radix(hex, 16).ok()?;
    let (r, g, b, a) = match hex.len() {
        3 => {
            let r = (v >> 8) & 0xf;
            let g = (v >> 4) & 0xf;
            let b = v & 0xf;
            (r * 17, g * 17, b * 17, 255)
        }
        4 => {
            let r = (v >> 12) & 0xf;
            let g = (v >> 8) & 0xf;
            let b = (v >> 4) & 0xf;
            let a = v & 0xf;
            (r * 17, g * 17, b * 17, a * 17)
        }
        6 => ((v >> 16) & 0xff, (v >> 8) & 0xff, v & 0xff, 255),
        8 => (
            (v >> 24) & 0xff,
            (v >> 16) & 0xff,
            (v >> 8) & 0xff,
            v & 0xff,
        ),
        _ => return None,
    };
    Some(Color {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: a as f32 / 255.0,
    })
}

fn parse_rgb_components(inner: &str) -> Option<Color> {
    // Accepts "r, g, b[, a]" and "r g b [/ a]"; components may be
    // numbers, percentages or `none`.
    let (rgb_part, alpha_part) = match inner.split_once('/') {
        Some((rgb, a)) => (rgb.trim(), Some(a.trim())),
        None => (inner, None),
    };
    let comps: Vec<&str> = if rgb_part.contains(',') {
        rgb_part.split(',').map(str::trim).collect()
    } else {
        rgb_part.split_whitespace().collect()
    };
    if comps.len() < 3 {
        return None;
    }
    let chan = |s: &str| -> Option<f32> {
        if s.eq_ignore_ascii_case("none") {
            return Some(0.0);
        }
        if let Some(pct) = s.strip_suffix('%') {
            return pct.trim().parse::<f32>().ok().map(|v| v / 100.0);
        }
        s.parse::<f32>().ok().map(|v| v / 255.0)
    };
    let r = chan(comps[0])?;
    let g = chan(comps[1])?;
    let b = chan(comps[2])?;
    let a = match alpha_part {
        Some(a) => {
            if let Some(pct) = a.strip_suffix('%') {
                pct.trim().parse::<f32>().ok()? / 100.0
            } else {
                a.parse::<f32>().ok()?
            }
        }
        None if comps.len() >= 4 => chan_alpha(comps[3])?,
        None => 1.0,
    };
    Some(Color { r, g, b, a })
}

fn chan_alpha(s: &str) -> Option<f32> {
    if s.eq_ignore_ascii_case("none") {
        return Some(0.0);
    }
    if let Some(pct) = s.strip_suffix('%') {
        return pct.trim().parse::<f32>().ok().map(|v| v / 100.0);
    }
    s.parse::<f32>().ok()
}

/// Which CPUI font kind a parsed spec resolves to. The terminal registers
/// its configured family as a custom [`FontSet`] stack; callers pass the
/// `FontKind` that `FontSet::add` returned (or [`FontKind::Mono`] to use
/// the platform mono stack).
#[derive(Debug, Clone, Copy)]
pub struct TerminalFont {
    pub kind: FontKind,
}

impl Default for TerminalFont {
    fn default() -> Self {
        TerminalFont {
            kind: FontKind::Mono,
        }
    }
}

/// A parsed `fill_text` font string — the scene emits CSS shorthand like
/// `"italic bold 12px JetBrains Mono"`. The family is validated by the
/// font stack, not here; `kind` selects which registered stack draws it.
#[derive(Debug, Clone)]
pub struct ParsedFont {
    pub font: Font,
    /// the `NNpx` size from the spec
    pub size: f32,
}

/// Parse the scene's draw font. Unknown weight/style tokens are ignored;
/// the family is everything after the size token (same shorthand order
/// as `GhosttyScene::font_for` emits). Returns `None` when no `NNpx`
/// token is present.
pub fn parse_font_spec(spec: &str, kind: FontKind) -> Option<ParsedFont> {
    let mut italic = false;
    let mut bold = false;
    let mut size: Option<f32> = None;
    let mut family_start = None;
    for (i, tok) in spec.split_whitespace().enumerate() {
        match tok {
            "italic" | "oblique" => italic = true,
            "bold" | "bolder" => bold = true,
            "lighter" | "normal" => {}
            t if t.ends_with("px") => {
                size = t.trim_end_matches("px").parse::<f32>().ok();
                family_start = Some(i + 1);
                break;
            }
            _ => {}
        }
    }
    let size = size?;
    // The family tail must be non-empty for the spec to be meaningful;
    // the scene always emits one, but a bare "12px" falls back to the
    // platform default rather than silently dropping the op.
    let _family = family_start.map(|i| {
        spec.split_whitespace()
            .skip(i)
            .collect::<Vec<_>>()
            .join(" ")
    });
    let mut font = Font::new(kind, size);
    if bold {
        font.weight = FontWeight(font.weight.0 + 300);
    }
    font.italic = italic;
    Some(ParsedFont { font, size })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_colors() {
        let c = parse_color("#336699").unwrap();
        assert!((c.a - 1.0).abs() < f32::EPSILON);
        let c = parse_color("#369c").unwrap();
        assert!((c.a - 0.8).abs() < 0.01);
        let c = parse_color("#11223344").unwrap();
        assert!((c.a - 0x44 as f32 / 255.0).abs() < 0.01);
        assert!(parse_color("#12").is_none());
        assert!(parse_color("#gggggg").is_none());
    }

    #[test]
    fn parses_rgb_function_colors() {
        let c = parse_color("rgba(120,160,255,0.28)").unwrap();
        assert!((c.a - 0.28).abs() < 0.001);
        let c = parse_color("rgb(255, 0, 0)").unwrap();
        assert!((c.a - 1.0).abs() < f32::EPSILON);
        let c = parse_color("rgb(100% 0% 0% / 50%)").unwrap();
        assert!((c.r - 1.0).abs() < 0.001 && (c.a - 0.5).abs() < 0.001);
        assert!(parse_color("rgb(1,2)").is_none());
        assert!(parse_color("hsl(0,0%,0%)").is_none());
    }

    #[test]
    fn parses_font_spec() {
        let f = parse_font_spec("italic bold 12px JetBrains Mono", FontKind::Mono).unwrap();
        assert_eq!(f.size, 12.0);
        assert!(f.font.italic);
        assert!(f.font.weight.0 > FontWeight::NORMAL.0);
        let f = parse_font_spec("12px Menlo", FontKind::Mono).unwrap();
        assert!(!f.font.italic);
        assert!(parse_font_spec("bold Menlo", FontKind::Mono).is_none());
    }
}
