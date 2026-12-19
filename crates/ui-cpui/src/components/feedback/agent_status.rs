//! CPUI port of `src/components/agent/identityIcon.tsx`,
//! `src/components/agent/providerIcon.tsx` (generic-mark half) and
//! `src/components/agent/statusBadge.tsx` (issue #937).
//!
//! Spec source: `AgentIdentityIcon` slot densities `md`=20px /
//! `sm`=16px / `lg`=24px containing the brand mark, a perimeter
//! status ring (viewBox 20, r=8.75, stroke 1.5 — 2.0 for blocked)
//! and per-status markers. Ring grammar: working = rotating ~30%
//! primary arc; blocked = heavier destructive ring + centered "!"
//! disc; done = success ring + corner check badge; idle = quiet
//! muted ring; unknown/other = dashed muted ring + corner "?".
//!
//! Brand marks: Web resolves T3 path data / bundled monochrome SVGs
//! / lucide `Bot` via `shared/agent-icons.json`. CPUI has no SVG
//! renderer — every family renders the generic mark approximation
//! (Sparkle glyph, muted) while the icon-source table is still
//! consumed for the asset-axis buckets (`t3`/`svg`→svg|img,
//! `generic`→icon). Recorded diff: brand artwork is not reproduced.
//!
//! `AgentStatusBadge` = `inline-flex items-center gap-1 text-2xs`
//! with the `sm` icon and a status-colored label.

use cpui::{Font, Painter, Rect, Ui};
use crate::lucide::Icon;
use serde_json::Value;
use std::sync::OnceLock;

use crate::manifest::Node;
use crate::mount::MountCx;

use super::overlay::{prop_f32, prop_str, text};

const TAU: f32 = std::f32::consts::TAU;

/// `shared/agent-icons.json` — the single source of truth for
/// kind -> icon-source resolution (issue #335 contract).
const AGENT_ICONS_JSON: &str = include_str!("../../../../../shared/agent-icons.json");

#[derive(Clone, Copy, PartialEq)]
enum IconFamily {
    T3,
    Svg,
    Generic,
}

struct AgentIcons {
    agents: serde_json::Map<String, Value>,
    aliases: serde_json::Map<String, Value>,
}

fn agent_icons() -> &'static AgentIcons {
    static ICONS: OnceLock<AgentIcons> = OnceLock::new();
    ICONS.get_or_init(|| {
        let v: Value = serde_json::from_str(AGENT_ICONS_JSON).expect("agent-icons.json");
        AgentIcons {
            agents: v["agents"].as_object().cloned().unwrap_or_default(),
            aliases: v["aliases"].as_object().cloned().unwrap_or_default(),
        }
    })
}

pub(crate) fn normalize_kind(label: &str) -> String {
    let key = label.trim().to_lowercase().replace([' ', '_'], "-");
    if key.is_empty() {
        return String::new();
    }
    agent_icons()
        .aliases
        .get(&key)
        .and_then(Value::as_str)
        .unwrap_or(&key)
        .to_string()
}

/// `normalizeAgentKind` (`src/components/agent/kind.ts`) — the
/// `isAgentKindName` normalization: `label.trim().toLowerCase()` then
/// `[\s_]+` runs collapse to a single `-`, alias-resolved through
/// `shared/agent-icons.json`. `""` for empty input.
fn normalize_kind_ts(label: &str) -> String {
    let mut out = String::new();
    let mut in_sep = false;
    for c in label.trim().chars().flat_map(char::to_lowercase) {
        if c.is_whitespace() || c == '_' {
            if !in_sep {
                out.push('-');
                in_sep = true;
            }
        } else {
            out.push(c);
            in_sep = false;
        }
    }
    if out.is_empty() {
        return out;
    }
    agent_icons()
        .aliases
        .get(&out)
        .and_then(Value::as_str)
        .unwrap_or(&out)
        .to_string()
}

/// `isAgentKindName` — whether `name` is just another spelling of the
/// agent kind (the kind label, not a work title or user name). Case
/// and manifest alias variants count; sidebar rows use it to keep the
/// kind icon-only instead of repeating the label as meta (issue #335).
pub fn is_agent_kind_name(name: &str, kind: Option<&str>) -> bool {
    let Some(kind) = kind else { return false };
    let normalized_kind = normalize_kind_ts(kind);
    !normalized_kind.is_empty() && normalize_kind_ts(name) == normalized_kind
}

/// `agentIconSource` — `t3` | `svg` | `generic`.
fn icon_family(agent: &str) -> IconFamily {
    let kind = normalize_kind(agent);
    if kind.is_empty() || !agent_icons().agents.contains_key(&kind) {
        return IconFamily::Generic;
    }
    match agent_icons().agents[&kind]["icon"].as_str() {
        Some("t3") => IconFamily::T3,
        Some("svg") => IconFamily::Svg,
        _ => IconFamily::Generic,
    }
}

/// GLYPH table: (slot, mark, overlay, badge) px —
/// md 20/12/14/12, sm 16/10/12/10, lg 24/14/16/14.
fn glyph_metrics(size: &str) -> (f32, f32, f32, f32) {
    match size {
        "sm" => (16.0, 10.0, 12.0, 10.0),
        "lg" => (24.0, 14.0, 16.0, 14.0),
        _ => (20.0, 12.0, 14.0, 12.0),
    }
}

/// `AgentIdentityIcon` — brand mark + status ring + marker layers,
/// all painted in one canvas (CPUI canvases take no layout
/// alignment; coordinates are computed in paint space).
pub fn render_identity(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    // `drop-first-asset` fault: the first icon-bearing node drops its
    // glyph and asset counts entirely (spinner.rs convention).
    if cx.drop_asset && cx.asset_drop_index == Some(cx.component_index) {
        return;
    }
    let agent = prop_str(props, "agent").unwrap_or("").to_string();
    let status = prop_str(props, "status").unwrap_or("idle").to_string();
    let size = prop_str(props, "size").unwrap_or("md").to_string();
    // `scale` (toast collapsed-deck transforms): multiplies every metric
    // the way the Web leg's `transform: scale()` does — CPUI has no
    // transform primitive.
    let scale = prop_f32(props, "scale").unwrap_or(1.0);
    let (slot, mark, overlay, badge) = glyph_metrics(&size);
    let (slot, mark, overlay, badge) = (slot * scale, mark * scale, overlay * scale, badge * scale);

    // Asset parity with the Web leg: brand family bucket + ring svg
    // (+ lucide check for `done`). `SvgAssetIcon` renders an <img>
    // AND an <svg> fallback on the Web side — count both.
    let family = icon_family(&agent);
    match family {
        IconFamily::T3 => cx.assets_svg += 1, // inline <svg> path data
        IconFamily::Svg => {
            cx.assets_img += 1; // bundled <img> asset
            cx.assets_svg += 1; // <svg> fallback wrapper
        }
        IconFamily::Generic => cx.assets_icon += 1, // lucide Bot
    }
    cx.assets_svg += 1; // StatusRing <svg>
    if status == "done" {
        cx.assets_icon += 1; // lucide Check badge
    }

    let muted = cx.tokens.muted_foreground;
    let destructive = cx.tokens.destructive;
    let success = cx.tokens.success;
    let primary = cx.tokens.primary;
    let white = cx.tokens.primary_foreground;

    if status == "working" {
        crate::components::ambient_repaint(ui);
    }
    let elapsed = ui.elapsed().as_secs_f32();

    // The Web `SvgAssetIcon` mark is a mark-sized <img> centered in
    // the slot — it gets its own node so bounds match the Web leg.
    let paint_icon = move |p: &mut Painter<'_>| {
        let c = slot / 2.0;
        // Brand mark — generic Sparkle approximation for every family.
        let m = mark / 2.0;
        // Generic agent glyph — canonical `Bot` (agentIcons.tsx
        // `GenericAgentIcon`), replacing the Sparkle approximation.
        let (data, width) = Icon::Bot.strokes();
        p.icon_strokes(data, width, Rect::new(c - m, c - m, mark, mark), muted);
        // Status ring — viewBox 20, r 8.75, stroke 1.5 (2.0 blocked).
        let r = slot * 0.4375;
        let unit = slot / 20.0;
        match status.as_str() {
            "working" => {
                // ~30% arc rotating like the CSS spin; visibility
                // gating / reduced-motion are not modeled (diff).
                let rot = elapsed * TAU / 0.9;
                let segs = 10;
                let arc = TAU * 0.30;
                for i in 0..segs {
                    let t0 = rot + i as f32 / segs as f32 * arc;
                    let t1 = rot + (i + 1) as f32 / segs as f32 * arc;
                    p.line(
                        (c + r * t0.cos(), c + r * t0.sin()),
                        (c + r * t1.cos(), c + r * t1.sin()),
                        1.5 * unit,
                        primary,
                    );
                }
            }
            "blocked" => {
                let pulse = 0.55 + 0.45 * (elapsed * TAU / 1.6).sin().abs();
                p.circle((c, c), r, 2.0 * unit, destructive.alpha(pulse));
            }
            "done" => p.circle((c, c), r, 1.5 * unit, success),
            "idle" => p.circle((c, c), r, 1.5 * unit, muted.alpha(0.6)),
            _ => {
                // dashed muted ring (5-on/5-off over pathLength 100).
                for i in 0..20usize {
                    if i % 2 == 0 {
                        let a0 = i as f32 / 20.0 * TAU;
                        let a1 = (i + 1) as f32 / 20.0 * TAU;
                        p.line(
                            (c + r * a0.cos(), c + r * a0.sin()),
                            (c + r * a1.cos(), c + r * a1.sin()),
                            1.5 * unit,
                            muted.alpha(0.6),
                        );
                    }
                }
            }
        }
        // Markers.
        match status.as_str() {
            "blocked" => {
                // Centered destructive disc with "!" — covers the mark.
                let pad = overlay * 0.08;
                let d = overlay - pad * 2.0;
                let x = c - d / 2.0;
                p.rounded(Rect::new(x, x, d, d), d / 2.0, destructive);
                p.text(
                    Font::ui(d * 0.62).bold(),
                    (x + d * 0.30, x + d * 0.16),
                    "!",
                    white,
                );
            }
            "done" => {
                // Corner success badge with check — inside-slot
                // approximation of the -bottom-1 -right-1 overhang.
                let bx = slot - badge * 0.7;
                let by = slot - badge * 0.7;
                p.rounded(Rect::new(bx, by, badge, badge), badge / 2.0, success);
                // Canonical badge `Check` renders strokeWidth 3.5.
                let (data, _) = Icon::Check.strokes();
                p.icon_strokes(data, 3.5, Rect::new(bx + badge * 0.2, by + badge * 0.2, badge * 0.6, badge * 0.6), white);
            }
            "idle" | "working" => {}
            _ => {
                let bx = slot - badge * 0.7;
                let by = slot - badge * 0.7;
                p.rounded(
                    Rect::new(bx, by, badge, badge),
                    badge / 2.0,
                    muted.alpha(0.2),
                );
                p.text(
                    Font::ui(badge * 0.62).bold(),
                    (bx + badge * 0.28, by + badge * 0.14),
                    "?",
                    muted,
                );
            }
        }
    };
    if family == IconFamily::Svg {
        // Stack centers the mark-sized <img> node in the slot — the
        // Web `SvgAssetIcon` bounds.
        ui.stack()
            .w(slot)
            .h(slot)
            .justify_center()
            .items_center()
            .children(|ui| {
                ui.canvas(slot, slot).paint(paint_icon);
                ui.canvas(mark, mark)
                    .aria_role(cpui::accesskit::Role::Image)
                    .aria_label("")
                    .paint(|_| {});
            });
    } else {
        ui.canvas(slot, slot).paint(paint_icon);
    }
}

/// `AgentStatusBadge` — `inline-flex items-center gap-1 text-2xs`
/// status-colored label led by the `sm` identity icon.
pub fn render_badge(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let status = prop_str(props, "status").unwrap_or("idle").to_string();
    let agent = prop_str(props, "agent").unwrap_or("").to_string();
    let label = match status.as_str() {
        "working" => "Working",
        "blocked" => "Blocked",
        "done" => "Done",
        "idle" => "Idle",
        _ => "Unknown",
    }
    .to_string();
    let color = match status.as_str() {
        "working" => cx.tokens.primary,
        "blocked" => cx.tokens.warning,
        "done" => cx.tokens.success,
        _ => cx.tokens.muted_foreground,
    };
    let icon_props = serde_json::json!({
        "agent": agent,
        "status": status,
        "size": "sm",
    });
    ui.row().items_center().gap(4.0).children(|ui| {
        render_identity(ui, &icon_props, &[], cx);
        text(ui, &label, 11.0, color);
    });
}

/// `shared/agent-icons.json` `icon:"svg"` kinds → vendored monochrome
/// marks (`agent_icons/`, copies of the canonical
/// `src/components/agent/icons/` assets the Electron `SvgAssetIcon`
/// renders). `rasterize_shell_mark` flattens each to the shell ink —
/// the CPUI port of the canonical `currentColor` recolor.
const SVG_MARKS: &[(&str, &[u8])] = &[
    ("agy", include_bytes!("agent_icons/assistants/agy.svg")),
    ("amp", include_bytes!("agent_icons/cli/amp.svg")),
    ("cline", include_bytes!("agent_icons/assistants/cline.svg")),
    ("copilot", include_bytes!("agent_icons/assistants/copilot.svg")),
    ("devin", include_bytes!("agent_icons/assistants/devin.svg")),
    ("droid", include_bytes!("agent_icons/cli/droid.svg")),
    ("gemini", include_bytes!("agent_icons/assistants/gemini.svg")),
    ("kilo", include_bytes!("agent_icons/cli/kilo.svg")),
    ("kimi", include_bytes!("agent_icons/cli/kimi.svg")),
    ("mastracode", include_bytes!("agent_icons/cli/mastracode.svg")),
    ("omp", include_bytes!("agent_icons/cli/omp.svg")),
    ("qodercli", include_bytes!("agent_icons/cli/qodercli.svg")),
    ("qwen", include_bytes!("agent_icons/cli/qwen.svg")),
];

static SVG_MARK_DARK: [OnceLock<cpui::Bitmap>; SVG_MARKS.len()] =
    [const { OnceLock::new() }; SVG_MARKS.len()];
static SVG_MARK_LIGHT: [OnceLock<cpui::Bitmap>; SVG_MARKS.len()] =
    [const { OnceLock::new() }; SVG_MARKS.len()];

/// `(index, svg)` for a normalized `icon:"svg"` kind.
fn svg_mark(kind: &str) -> Option<(usize, &'static [u8])> {
    SVG_MARKS
        .iter()
        .enumerate()
        .find(|(_, (k, _))| *k == kind)
        .map(|(i, (_, bytes))| (i, *bytes))
}

#[cfg(test)]
pub(crate) fn svg_mark_for_test(kind: &str) -> Option<(usize, &'static [u8])> {
    svg_mark(&normalize_kind(kind))
}

/// Pen's agent mark for compact shell rows and shelf summaries.
pub(crate) fn shell_agent_mark(ui: &mut Ui<'_>, kind: &str, size: f32) {
    const CLAUDE: &[u8] =
        include_bytes!("../../../../herdr-ui/assets/agent-icons/brand/claude/dark.svg");
    const CODEX: &[u8] =
        include_bytes!("../../../../herdr-ui/assets/agent-icons/brand/codex/dark.svg");
    static CLAUDE_MARK: OnceLock<cpui::Bitmap> = OnceLock::new();
    static CODEX_DARK: OnceLock<cpui::Bitmap> = OnceLock::new();
    static CODEX_LIGHT: OnceLock<cpui::Bitmap> = OnceLock::new();

    let dark = ui.theme().is_dark();
    let t = crate::tokens::tokens(dark);
    let kind = normalize_kind(kind);
    match kind.as_str() {
        "claude" => ui.decorative_image(
            CLAUDE_MARK.get_or_init(|| rasterize_shell_mark(CLAUDE, t.agent_claude)),
            size,
            size,
        ),
        "codex" => {
            let mark = if dark { &CODEX_DARK } else { &CODEX_LIGHT };
            ui.decorative_image(
                mark.get_or_init(|| rasterize_shell_mark(CODEX, t.agent_codex)),
                size,
                size,
            );
        }
        _ => {
            if let Some((index, svg)) = svg_mark(&kind) {
                let cells = if dark { &SVG_MARK_DARK } else { &SVG_MARK_LIGHT };
                ui.decorative_image(
                    cells[index].get_or_init(|| {
                        rasterize_shell_mark(svg, t.sidebar_muted_foreground)
                    }),
                    size,
                    size,
                );
            } else {
                let (strokes, width) = Icon::Bot.strokes();
                ui.stroke_icon(strokes, width, size, t.sidebar_muted_foreground);
            }
        }
    }
}

fn rasterize_shell_mark(svg: &[u8], color: cpui::Color) -> cpui::Bitmap {
    use resvg::{tiny_skia, usvg};

    const SIZE: u32 = 64;
    let tree = usvg::Tree::from_data(svg, &usvg::Options::default()).expect("bundled agent icon");
    let mut pixmap = tiny_skia::Pixmap::new(SIZE, SIZE).expect("agent icon raster");
    let scale = SIZE as f32 / tree.size().width().max(tree.size().height());
    let offset_x = (SIZE as f32 - tree.size().width() * scale) * 0.5;
    let offset_y = (SIZE as f32 - tree.size().height() * scale) * 0.5;
    let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(offset_x, offset_y);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let [r, g, b] = [color.r, color.g, color.b].map(|channel| (channel * 255.0).round() as u8);
    let mut rgba = pixmap.take();
    let (pixels, _) = rgba.as_chunks_mut::<4>();
    for pixel in pixels {
        pixel[..3].copy_from_slice(&[r, g, b]);
    }
    cpui::Bitmap::from_rgba(SIZE, SIZE, rgba).expect("agent icon pixels")
}

/// `AgentProviderIcon` (`agentIcons.tsx`) — the brand mark alone, no
/// status ring. Same Sparkle approximation and asset bucketing as
/// `AgentIdentityIcon`; `className` size variants are not parsed
/// (fixed 14px = `size-3.5`, recorded diff).
pub fn render_provider_icon(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    if cx.drop_asset && cx.asset_drop_index == Some(cx.component_index) {
        return;
    }
    let agent = prop_str(props, "agent").unwrap_or("");
    let family = icon_family(agent);
    match family {
        IconFamily::T3 => cx.assets_svg += 1,
        IconFamily::Svg => {
            cx.assets_img += 1;
            cx.assets_svg += 1;
        }
        IconFamily::Generic => cx.assets_icon += 1,
    }
    let muted = cx.tokens.icon_muted;
    let canvas = ui.canvas(14.0, 14.0);
    let canvas = if family == IconFamily::Svg {
        canvas
            .aria_role(cpui::accesskit::Role::Image)
            .aria_label("")
    } else {
        canvas
    };
    canvas.paint(move |p| {
        {
            let (data, width) = Icon::Bot.strokes();
            p.icon_strokes(data, width, Rect::new(1.0, 1.0, 12.0, 12.0), muted);
        }
    });
}
