//! Agent identity/status glyph for the GPUI shell (issue #419).
//!
//! Ports the `AgentIdentityIcon` grammar from `src/components/
//! agentIdentityIcon.tsx`: the brand provider mark leads the row inside
//! a perimeter status ring, and `agent_status` adds a centered overlay
//! marker where the state asks for attention. Kind → icon-family
//! resolution consumes `shared/agent-icons.json` (the canonical manifest
//! `agentKind.ts` binds to the same table) rather than duplicating it.
//!
//! Asset families:
//! - `t3` — colored brand artwork generated from `agentIconData.ts` into
//!   `assets/agent-icons/brand/*.svg` (light/dark variants), rendered
//!   through `img()` so gradients/brand colors survive.
//! - `svg` — the vendored monochrome `web/src/components/agent/icons/*.svg`
//!   assets, rendered through gpui's monochrome `svg()` element so they
//!   take the surrounding text color exactly like the TS SVG-filter
//!   recolor path.
//! - `generic` — the lucide-style Bot glyph for unknown kinds.
//!
//! Status grammar (same state mapping as the TS component):
//! working = rotating primary arc, blocked = heavier destructive ring +
//! centered "!" disc, done = success ring + corner check badge, idle =
//! quiet muted solid ring, unknown/other = dashed muted ring + "?" badge.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

use gpui::{
    div, img, px, radians, svg, AnyElement, AssetSource, Animation, AnimationExt, ElementId,
    Hsla, IntoElement, ParentElement, SharedString, Styled, Transformation,
};
use ui_kit::metrics::reduced_motion;
use ui_kit::tokens::Palette;

const MANIFEST_JSON: &str = include_str!("../../../../shared/agent-icons.json");

#[derive(Debug)]
struct IconManifest {
    aliases: HashMap<String, String>,
    /// canonical kind -> manifest `icon` family (`t3` / `svg` / `generic`).
    agents: HashMap<String, String>,
}

static MANIFEST: LazyLock<IconManifest> = LazyLock::new(|| {
    let value: serde_json::Value =
        serde_json::from_str(MANIFEST_JSON).expect("shared/agent-icons.json must parse");
    let aliases = value["aliases"]
        .as_object()
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let agents = value["agents"]
        .as_object()
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, v)| {
                    v.get("icon")
                        .and_then(|icon| icon.as_str())
                        .map(|icon| (k.clone(), icon.to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    IconManifest { aliases, agents }
});

/// `agentKind.ts::normalizeAgentKind` — separator-insensitive canonical
/// spelling (`GitHub Copilot`, `github_copilot`, `github-copilot` agree).
fn normalize_agent_kind(label: &str) -> String {
    label
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_whitespace() || c == '_' { '-' } else { c })
        .collect()
}

/// `agentKind.ts::canonicalAgentKind` — canonical kind or `None` for
/// labels outside the manifest.
pub fn canonical_agent_kind(agent: Option<&str>) -> Option<String> {
    let raw = agent?.trim();
    if raw.is_empty() {
        return None;
    }
    let key = normalize_agent_kind(raw);
    if key.is_empty() {
        return None;
    }
    if let Some(alias) = MANIFEST.aliases.get(&key) {
        return MANIFEST.agents.contains_key(alias).then(|| alias.clone());
    }
    MANIFEST.agents.contains_key(&key).then_some(key)
}

/// Icon renderer family from the manifest (`t3` / `svg` / `generic`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconFamily {
    T3,
    Svg,
    Generic,
}

fn icon_family(kind: &str) -> IconFamily {
    match MANIFEST.agents.get(kind).map(String::as_str) {
        Some("t3") => IconFamily::T3,
        Some("svg") => IconFamily::Svg,
        _ => IconFamily::Generic,
    }
}

#[cfg(test)]
fn family_for(agent: Option<&str>) -> IconFamily {
    canonical_agent_kind(agent).as_deref().map(icon_family).unwrap_or(IconFamily::Generic)
}

/// Asset path for the brand mark inside the identity glyph, or `None`
/// when the generic glyph should render instead.
fn brand_asset(agent: Option<&str>, dark: bool) -> Option<String> {
    let kind = canonical_agent_kind(agent)?;
    match icon_family(&kind) {
        IconFamily::T3 => Some(format!(
            "agent-icons/brand/{kind}.{}",
            if dark { "dark" } else { "light" }
        )),
        IconFamily::Svg => Some(format!("agent-icons/mono/{kind}.svg")),
        IconFamily::Generic => Some("agent-icons/mono/generic.svg".to_string()),
    }
}

/// Whether the resolved palette is the dark scheme (for T3 light/dark
/// artwork variants). `Palette` carries no scheme flag; the background
/// lightness is the honest discriminator the token set already exposes.
fn palette_is_dark(p: &Palette) -> bool {
    p.background.l < 0.5
}

/// Glyph status bucket — the TS `AgentStatus` union collapses to the
/// five states the ring grammar distinguishes; every other herdr status
/// lands in `Unknown` (dashed ring + "?"), never silently idle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentGlyphStatus {
    Working,
    Blocked,
    Done,
    Idle,
    Unknown,
}

pub fn agent_glyph_status(status: Option<&str>) -> AgentGlyphStatus {
    match status.map(str::trim) {
        Some("working") => AgentGlyphStatus::Working,
        Some("blocked") => AgentGlyphStatus::Blocked,
        Some("done") => AgentGlyphStatus::Done,
        Some("idle") => AgentGlyphStatus::Idle,
        _ => AgentGlyphStatus::Unknown,
    }
}

/// Density contract from `agentIdentityIcon.tsx` `GLYPH`: `md` (20px)
/// leads agent rows, `sm` (16px) dense chrome, `lg` (24px) toasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentIconSize {
    Sm,
    Md,
    Lg,
}

impl AgentIconSize {
    fn metrics(self) -> GlyphMetrics {
        match self {
            Self::Sm => GlyphMetrics {
                slot: 16.0,
                mark: 10.0,
                overlay: 12.0,
                overlay_text: 8.0,
                badge: 10.0,
                badge_top: 8.0,
                badge_check: 6.0,
            },
            Self::Md => GlyphMetrics {
                slot: 20.0,
                mark: 12.0,
                overlay: 14.0,
                overlay_text: 10.0,
                badge: 12.0,
                badge_top: 12.0,
                badge_check: 8.0,
            },
            Self::Lg => GlyphMetrics {
                slot: 24.0,
                mark: 14.0,
                overlay: 16.0,
                overlay_text: 12.0,
                badge: 14.0,
                badge_top: 14.0,
                badge_check: 10.0,
            },
        }
    }
}

#[derive(Clone, Copy)]
struct GlyphMetrics {
    slot: f32,
    mark: f32,
    overlay: f32,
    overlay_text: f32,
    badge: f32,
    badge_top: f32,
    badge_check: f32,
}

fn ring_path(status: AgentGlyphStatus) -> &'static str {
    match status {
        AgentGlyphStatus::Working => "agent-ring/working.svg",
        AgentGlyphStatus::Blocked => "agent-ring/blocked.svg",
        AgentGlyphStatus::Done => "agent-ring/done.svg",
        AgentGlyphStatus::Idle => "agent-ring/idle.svg",
        AgentGlyphStatus::Unknown => "agent-ring/unknown.svg",
    }
}

fn ring_color(status: AgentGlyphStatus, p: &Palette) -> Hsla {
    match status {
        AgentGlyphStatus::Working => p.primary,
        AgentGlyphStatus::Blocked => p.destructive,
        AgentGlyphStatus::Done => p.success,
        AgentGlyphStatus::Idle | AgentGlyphStatus::Unknown => p.muted_foreground.opacity(0.6),
    }
}

fn brand_mark(
    p: &Palette,
    agent: Option<&str>,
    m: GlyphMetrics,
) -> AnyElement {
    let dark = palette_is_dark(p);
    let Some(path) = brand_asset(agent, dark) else {
        return div()
            .w(px(m.mark)).h(px(m.mark))
            .flex()
            .items_center()
            .justify_center()
            .child(
                svg()
                    .path(SharedString::from("agent-icons/mono/generic.svg"))
                    .size_full()
                    .text_color(p.sidebar_muted_foreground),
            )
            .into_any_element();
    };

    // `t3` assets are colored brand artwork -> `img()`; `svg` assets are
    // monochrome -> gpui `svg()` so they inherit the text color like the
    // TS SVG-filter recolor.
    let is_t3 = path.starts_with("agent-icons/brand/");
    let mut slot = div()
        .w(px(m.mark)).h(px(m.mark))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0();
    if is_t3 {
        slot = slot.child(img(path).size_full());
    } else {
        let color = if canonical_agent_kind(agent).is_some() {
            p.sidebar_foreground
        } else {
            p.sidebar_muted_foreground
        };
        slot = slot.child(
            svg()
                .path(SharedString::from(path))
                .size_full()
                .text_color(color),
        );
    }
    slot.into_any_element()
}

fn status_marker(
    p: &Palette,
    status: AgentGlyphStatus,
    m: GlyphMetrics,
) -> Option<AnyElement> {
    match status {
        AgentGlyphStatus::Blocked => Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(m.overlay)).h(px(m.overlay))
                        .rounded_full()
                        .bg(p.destructive)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(m.overlay_text))
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(p.primary_foreground)
                        .child("!"),
                )
                .into_any_element(),
        ),
        AgentGlyphStatus::Done => Some(
            div()
                .absolute()
                .top(px(m.badge_top))
                .left(px(m.badge_top))
                .w(px(m.badge)).h(px(m.badge))
                .rounded_full()
                .bg(p.success)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    svg()
                        .path(SharedString::from("agent-markers/check.svg"))
                        .w(px(m.badge_check)).h(px(m.badge_check))
                        .text_color(p.primary_foreground),
                )
                .into_any_element(),
        ),
        AgentGlyphStatus::Unknown => Some(
            div()
                .absolute()
                .top(px(m.badge_top))
                .left(px(m.badge_top))
                .w(px(m.badge)).h(px(m.badge))
                .rounded_full()
                .bg(p.muted_foreground.opacity(0.2))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(m.overlay_text * 0.8))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(p.muted_foreground)
                .child("?")
                .into_any_element(),
        ),
        AgentGlyphStatus::Working | AgentGlyphStatus::Idle => None,
    }
}

/// Render the unified identity/status glyph. `element_id` keys the
/// working-ring animation state so rows never share animation phase.
pub fn agent_identity(
    p: &Palette,
    agent: Option<&str>,
    status: AgentGlyphStatus,
    size: AgentIconSize,
    element_id: impl Into<ElementId>,
) -> AnyElement {
    let m = size.metrics();
    let mut root = div()
        .relative()
        .w(px(m.slot))
        .h(px(m.slot))
        .flex_shrink_0()
        // Center the 12px mark inside the 20px slot: the ring's inner
        // edge (r=8px) keeps the same air the TS `size-3` mark gets.
        .flex()
        .items_center()
        .justify_center()
        .child(brand_mark(p, agent, m));

    let ring = svg()
        .path(SharedString::from(ring_path(status)))
        .size_full()
        .text_color(ring_color(status, p));
    let ring_element: AnyElement = if status == AgentGlyphStatus::Working
        && !reduced_motion()
    {
        ring.with_animation(
            element_id,
            Animation::new(Duration::from_millis(1200)).repeat(),
            |el, delta| {
                el.with_transformation(Transformation::rotate(radians(
                    delta * std::f32::consts::TAU,
                )))
            },
        )
        .into_any_element()
    } else {
        ring.into_any_element()
    };
    root = root.child(div().absolute().top_0().left_0().size_full().child(ring_element));

    if let Some(marker) = status_marker(p, status, m) {
        root = root.child(marker);
    }
    root.into_any_element()
}

/// Convenience for callers that still carry the raw herdr status string.
pub fn agent_identity_for_status(
    p: &Palette,
    agent: Option<&str>,
    status: Option<&str>,
    size: AgentIconSize,
    element_id: impl Into<ElementId>,
) -> AnyElement {
    agent_identity(p, agent, agent_glyph_status(status), size, element_id)
}

/// Embedded asset source for the glyph SVGs. `Application::with_assets`
/// installs this once; test hosts that keep the `()` source simply get
/// no glyph art (rows still lay out — `svg()`/`img()` miss quietly).
pub struct AgentIconAssets;

impl AssetSource for AgentIconAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let bytes: Option<&'static [u8]> = match path {
            "agent-icons/mono/generic.svg" => Some(include_bytes!(
                "../../assets/agent-icons/mono_generic.svg"
            )),
            "agent-markers/check.svg" => {
                Some(include_bytes!("../../assets/agent-markers_check.svg"))
            }
            "agent-ring/working.svg" => Some(include_bytes!("../../assets/agent-ring/working.svg")),
            "agent-ring/blocked.svg" => Some(include_bytes!("../../assets/agent-ring/blocked.svg")),
            "agent-ring/done.svg" => Some(include_bytes!("../../assets/agent-ring/done.svg")),
            "agent-ring/idle.svg" => Some(include_bytes!("../../assets/agent-ring/idle.svg")),
            "agent-ring/unknown.svg" => {
                Some(include_bytes!("../../assets/agent-ring/unknown.svg"))
            }
            _ => brand_svg(path)
                .or_else(|| mono_svg(path))
                .or_else(|| crate::icons::ui_icon_svg(path)),
        };
        Ok(bytes.map(Cow::Borrowed))
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

fn brand_svg(path: &str) -> Option<&'static [u8]> {
    let file = path.strip_prefix("agent-icons/brand/")?;
    Some(match file {
        "opencode.light.svg" => include_bytes!("../../assets/agent-icons/brand/opencode/light.svg"),
        "opencode.dark.svg" => include_bytes!("../../assets/agent-icons/brand/opencode/dark.svg"),
        "pi.light.svg" => include_bytes!("../../assets/agent-icons/brand/pi/light.svg"),
        "pi.dark.svg" => include_bytes!("../../assets/agent-icons/brand/pi/dark.svg"),
        "cursor.light.svg" => include_bytes!("../../assets/agent-icons/brand/cursor/light.svg"),
        "cursor.dark.svg" => include_bytes!("../../assets/agent-icons/brand/cursor/dark.svg"),
        "grok.light.svg" => include_bytes!("../../assets/agent-icons/brand/grok/light.svg"),
        "grok.dark.svg" => include_bytes!("../../assets/agent-icons/brand/grok/dark.svg"),
        "kiro.light.svg" => include_bytes!("../../assets/agent-icons/brand/kiro/light.svg"),
        "kiro.dark.svg" => include_bytes!("../../assets/agent-icons/brand/kiro/dark.svg"),
        "muse.light.svg" => include_bytes!("../../assets/agent-icons/brand/muse/light.svg"),
        "muse.dark.svg" => include_bytes!("../../assets/agent-icons/brand/muse/dark.svg"),
        "codex.light.svg" => include_bytes!("../../assets/agent-icons/brand/codex/light.svg"),
        "codex.dark.svg" => include_bytes!("../../assets/agent-icons/brand/codex/dark.svg"),
        "claude.light.svg" => include_bytes!("../../assets/agent-icons/brand/claude/light.svg"),
        "claude.dark.svg" => include_bytes!("../../assets/agent-icons/brand/claude/dark.svg"),
        _ => return None,
    })
}

fn mono_svg(path: &str) -> Option<&'static [u8]> {
    let kind = path.strip_prefix("agent-icons/mono/")?.strip_suffix(".svg")?;
    Some(match kind {
        "agy" => include_bytes!("../../../../web/src/components/agent/icons/assistants/agy.svg"),
        "amp" => include_bytes!("../../../../web/src/components/agent/icons/cli/amp.svg"),
        "cline" => include_bytes!("../../../../web/src/components/agent/icons/assistants/cline.svg"),
        "copilot" => include_bytes!("../../../../web/src/components/agent/icons/assistants/copilot.svg"),
        "devin" => include_bytes!("../../../../web/src/components/agent/icons/assistants/devin.svg"),
        "droid" => include_bytes!("../../../../web/src/components/agent/icons/cli/droid.svg"),
        "gemini" => include_bytes!("../../../../web/src/components/agent/icons/assistants/gemini.svg"),
        "kilo" => include_bytes!("../../../../web/src/components/agent/icons/cli/kilo.svg"),
        "kimi" => include_bytes!("../../../../web/src/components/agent/icons/cli/kimi.svg"),
        "mastracode" => {
            include_bytes!("../../../../web/src/components/agent/icons/cli/mastracode.svg")
        }
        "omp" => include_bytes!("../../../../web/src/components/agent/icons/cli/omp.svg"),
        "qodercli" => include_bytes!("../../../../web/src/components/agent/icons/cli/qodercli.svg"),
        "qwen" => include_bytes!("../../../../web/src/components/agent/icons/cli/qwen.svg"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_resolution_matches_agent_kind_rules() {
        assert_eq!(canonical_agent_kind(Some(" GitHub_Copilot ")).as_deref(), Some("copilot"));
        assert_eq!(canonical_agent_kind(Some("Claude")).as_deref(), Some("claude"));
        assert_eq!(canonical_agent_kind(Some("not-a-kind")), None);
        assert_eq!(family_for(Some("copilot")), IconFamily::Svg);
        assert_eq!(family_for(Some("claude")), IconFamily::T3);
        assert_eq!(family_for(Some("hermes")), IconFamily::Generic);
        assert_eq!(family_for(Some("constructor")), IconFamily::Generic);
    }

    #[test]
    fn glyph_status_buckets_unknown_separately() {
        assert_eq!(agent_glyph_status(Some("working")), AgentGlyphStatus::Working);
        assert_eq!(agent_glyph_status(Some("blocked")), AgentGlyphStatus::Blocked);
        assert_eq!(agent_glyph_status(Some("done")), AgentGlyphStatus::Done);
        assert_eq!(agent_glyph_status(Some("idle")), AgentGlyphStatus::Idle);
        assert_eq!(agent_glyph_status(Some("weird")), AgentGlyphStatus::Unknown);
        assert_eq!(agent_glyph_status(None), AgentGlyphStatus::Unknown);
    }

    #[test]
    fn asset_source_serves_every_glyph_family() {
        let assets = AgentIconAssets;
        for path in [
            "agent-icons/mono/generic.svg",
            "agent-icons/mono/agy.svg",
            "agent-icons/brand/claude.light.svg",
            "agent-icons/brand/claude.dark.svg",
            "agent-ring/working.svg",
            "agent-ring/blocked.svg",
            "agent-ring/done.svg",
            "agent-ring/idle.svg",
            "agent-ring/unknown.svg",
            "agent-markers/check.svg",
        ] {
            assert!(assets.load(path).unwrap().is_some(), "missing {path}");
        }
        assert!(assets.load("agent-icons/brand/nope.svg").unwrap().is_none());
    }
}
