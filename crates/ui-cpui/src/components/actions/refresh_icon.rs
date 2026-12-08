//! CPUI port of `src/components/ui/actions/refresh-icon.tsx` (issue #935).
//!
//! Spec source: `RefreshCw` lucide glyph, sizes `xs/sm/md/lg` =
//! 12/14/16/20px; `refreshing` adds `visible-animate-spin`. The spin
//! is a CSS keyframe rotation — the static mount paints the glyph
//! unrotated and records the motion diff (same class of approximation
//! as the skeleton pulse envelope).

use cpui::{IconName, Rect, Ui};
use serde_json::Value;

use super::overlay::prop_bool;
use crate::mount::MountCx;

/// `RefreshIcon` — refresh glyph; `refreshing` spin recorded as diff.
pub fn render_refresh_icon(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[crate::manifest::Node],
    cx: &mut MountCx,
) {
    let _refreshing = prop_bool(props, "refreshing");
    let size = match props.get("size").and_then(Value::as_str).unwrap_or("md") {
        "xs" => 12.0,
        "sm" => 14.0,
        "lg" => 20.0,
        _ => 16.0,
    };
    let color = cx.tokens.muted_foreground;
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    let (iw, ih, idx) = super::overlay::icon_canvas_metrics(cx, size);
    ui.canvas(iw, ih).paint(move |p| {
        if suppressed {
            return;
        }
        p.icon(
            IconName::Refresh,
            Rect::new(1.0 + idx, 1.0, size - 2.0, size - 2.0),
            color,
        );
    });
}
