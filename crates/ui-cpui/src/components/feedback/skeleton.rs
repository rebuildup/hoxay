//! CPUI port of `src/components/ui/feedback/skeleton.tsx` `Skeleton`
//! (issue #935).
//!
//! Spec source: `skeletonVariants` cva — `bg-muted-foreground/15
//! motion-safe:animate-skeleton`, shapes `block`(rounded-sm 4px) /
//! `card`(rounded-lg 8px) / `pill`(rounded-full).
//!
//! Sizing: the Web component is a bare `<div>` — stories size it via
//! `className`/`style`. The manifest cannot express Tailwind classes,
//! so the port honors `props.style.width`/`height` (`"160px"` → 160.0,
//! the same values a Web `style={{width:"160px"}}` produces). Other
//! `className` sizing is a ledgered gap.
//!
//! Pulse: same `animate-skeleton` approximation as
//! `surface.rs` — `ui.elapsed()`-driven alpha oscillation with
//! `request_repaint`, gated on continuous frames like the Web
//! `motion-safe` variant (the runner always supplies motion).
//!
//! Plain `<div>` on the Web leg — no role overlay.

use cpui::Ui;
use serde_json::Value;
use std::f32::consts::TAU;

use crate::manifest::Node;
use crate::mount::MountCx;

/// `"160px"`/`"10rem"`-style CSS lengths → px. Only px and unitless
/// numbers are honored; anything else falls back to `fallback`.
fn css_px(v: Option<&Value>, fallback: f32) -> f32 {
    let Some(s) = v.and_then(Value::as_str) else {
        return fallback;
    };
    let s = s.trim();
    if let Some(num) = s.strip_suffix("px") {
        num.trim().parse().unwrap_or(fallback)
    } else {
        s.parse().unwrap_or(fallback)
    }
}

pub fn render(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let shape = props
        .get("shape")
        .and_then(Value::as_str)
        .unwrap_or("block");
    let style = props.get("style");
    let w = css_px(style.and_then(|s| s.get("width")), 0.0);
    let h = css_px(style.and_then(|s| s.get("height")), 0.0);

    crate::components::ambient_repaint(ui);
    let elapsed = ui.elapsed().as_secs_f32();
    let strength = 0.75 + 0.25 * (elapsed * TAU / 2.4).cos();
    let mut el = ui.container(
        cpui::Style::default()
            .w(if w > 0.0 { w } else { 0.0 })
            .h(if h > 0.0 { h } else { 0.0 }),
    );
    el = el.bg(cx.tokens.skeleton.alpha(cx.tokens.skeleton.a * strength));
    el = match shape {
        "card" => el.rounded(8.0),
        "pill" => el.rounded_full(),
        _ => el.rounded(4.0),
    };
    el.children(|_| {});
}
