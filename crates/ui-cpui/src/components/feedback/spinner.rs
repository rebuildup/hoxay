//! CPUI port of `src/components/ui/feedback/spinner.tsx` `Spinner` (issue #913).
//!
//! Spec source: `LoaderCircleIcon` with `role="status"`,
//! `aria-label="Loading"`, sizes xs=12/sm=14/md=16/lg=20 px
//! (`size-3/3.5/4/5`), tone `current` (inherits color) or `muted`
//! (`text-muted-foreground`). The web glyph is a rotating arc; the CPUI
//! port paints an equivalent arc on a canvas that carries
//! `Role::Status` + the same accessible name.

use cpui::accesskit::Role;
use cpui::Ui;
use serde_json::Value;
use std::f32::consts::TAU;

use crate::manifest::Node;
use crate::mount::MountCx;
use crate::tokens::RADIUS_FULL;

fn size_px(size: &str) -> f32 {
    match size {
        "xs" => 12.0,
        "sm" => 14.0,
        "lg" => 20.0,
        _ => 16.0, // "md" and unmapped
    }
}

pub fn render(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let size = size_px(props.get("size").and_then(Value::as_str).unwrap_or("md"));
    let tone = props
        .get("tone")
        .and_then(Value::as_str)
        .unwrap_or("current");
    let color = if tone == "muted" {
        cx.tokens.muted_foreground
    } else {
        cx.tokens.foreground
    };

    // Asset axis: the arc glyph is this component's icon asset. The
    // `drop-first-asset` fault suppresses the glyph of the first
    // icon-bearing component node (index-stable across frame passes).
    let paint_glyph = !(cx.drop_asset && cx.asset_drop_index == Some(cx.component_index));
    if paint_glyph {
        cx.assets_icon += 1;
    }

    crate::components::ambient_repaint(ui);
    let elapsed = ui.elapsed().as_secs_f32();
    let rotation = elapsed * TAU / 0.9; // ~1 rev / 0.9s, close to CSS spin
    ui.canvas(size, size)
        .rounded(RADIUS_FULL)
        .aria_role(Role::Status)
        .aria_label("Loading")
        .paint(move |p| {
            if !paint_glyph {
                return;
            }
            let c = size / 2.0;
            let r = size * 0.42;
            let width = (size * 0.09).max(1.5);
            // Faint full ring (track), then a 270° arc head→tail fade.
            p.circle((c, c), r, width, color.alpha(0.2));
            let segs = 24;
            let arc = TAU * 0.75; // 270°
            for i in 0..segs {
                let t = i as f32 / segs as f32;
                let a0 = rotation + t * arc;
                let a1 = rotation + (t + 1.0 / segs as f32) * arc;
                let alpha = 0.15 + 0.85 * t;
                p.line(
                    (c + r * a0.cos(), c + r * a0.sin()),
                    (c + r * a1.cos(), c + r * a1.sin()),
                    width,
                    color.alpha(alpha),
                );
            }
        });
}
