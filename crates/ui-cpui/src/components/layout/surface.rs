//! CPUI ports of the loading surfaces in `src/components/plugins/surfaceLayout.tsx`
//! (issue #913).
//!
//! `SurfaceLoadingRows`: `flex flex-col gap-1.5` of rows
//! (`flex items-center gap-2 px-1.5 py-1.5`) each holding a `Skeleton`
//! pill `h-3 w-10` plus a second pill `h-3` at w-3/5|2/5|1/2 cycling by
//! index; `role="status"` + `aria-label={label}` + sr-only label.
//!
//! `SurfaceSkeletonRows`: `SurfaceGroup` (`rounded-xl border
//! border-border/60 bg-card/40`, `p-3 gap-2.5`) `role="status"
//! aria-label="Loading"` with up to 4 lines of pill `size-4` + bar
//! `h-3.5` at w-2/3|1/2|3/5|2/5.
//!
//! Skeleton fill is `bg-muted-foreground/15` with the `animate-skeleton`
//! pulse; both surfaces get a full-size canvas overlay carrying
//! `Role::Status` + the aria label.

use cpui::accesskit::Role;
use cpui::{Sizing, Ui};
use serde_json::Value;
use std::f32::consts::TAU;

use crate::manifest::Node;
use crate::mount::MountCx;
use crate::tokens::RADIUS_XL;

/// One pulsing skeleton bar. `w` is a [`Sizing`] so percentage widths
/// (`w-3/5` etc.) resolve against the row like the Web flex layout.
fn skeleton(ui: &mut Ui<'_>, cx: &MountCx, w: impl Into<Sizing>, h: f32, pill: bool) {
    let elapsed = ui.elapsed().as_secs_f32();
    // animate-skeleton: 2.4s opacity pulse (matches ui.skeleton()'s
    // 0.75..1.0 strength envelope).
    let strength = 0.75 + 0.25 * (elapsed * TAU / 2.4).cos();
    let mut el = ui
        .container(cpui::Style::default().w(w).h(h))
        .bg(cx.tokens.skeleton.alpha(cx.tokens.skeleton.a * strength));
    el = if pill {
        el.rounded_full()
    } else {
        el.rounded(4.0)
    };
    el.children(|_| {});
}

fn status_overlay(ui: &mut Ui<'_>, label: &str) {
    ui.canvas(Sizing::FILL, Sizing::FILL)
        .aria_role(Role::Status)
        .aria_label(label.to_string())
        .paint(|_| {});
}

pub fn render_loading_rows(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let label = props
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or("Loading")
        .to_string();
    let rows = props.get("rows").and_then(Value::as_u64).unwrap_or(4) as usize;
    // w-3/5, w-2/5, w-1/2 cycle (i % 3).
    const FRACTIONS: [f32; 3] = [0.6, 0.4, 0.5];

    // Call-site `className` padding (`px-2 py-1`, `pl-6`) arrives as
    // px/py/pl props — Web `flex flex-col gap-1.5` container padding.
    let px = props.get("px").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    let py = props.get("py").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    let pl = props
        .get("pl")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(px);
    crate::components::ambient_repaint(ui);
    // No `w_fill`: the Web root is a plain `flex flex-col` div — it
    // stretches under `items-stretch` parents and shrink-wraps under
    // `items-start` (the story runner's default align), which is what
    // collapses the `w-*` fraction skeletons to 0 like the Web leg.
    ui.stack().children(|ui| {
        ui.column()
            .gap(6.0)
            .pl(pl)
            .pr(px)
            .pt(py)
            .pb(py)
            .children(|ui| {
            for i in 0..rows {
                ui.row()
                    .items_center()
                    .gap(8.0)
                    .px(6.0)
                    .py(6.0)
                    .children(|ui| {
                        skeleton(ui, cx, 40.0, 12.0, true);
                        skeleton(ui, cx, Sizing::Percent(FRACTIONS[i % 3]), 12.0, true);
                    });
            }
        });
        status_overlay(ui, &label);
    });
}

pub fn render_skeleton_rows(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let rows = props.get("rows").and_then(Value::as_u64).unwrap_or(3) as usize;
    // SKELETON_LINES widths: w-2/3, w-1/2, w-3/5, w-2/5 (capped at 4).
    const FRACTIONS: [f32; 4] = [2.0 / 3.0, 0.5, 0.6, 0.4];

    crate::components::ambient_repaint(ui);
    // Same shrink/stretch contract as `render_loading_rows`: no
    // `w_fill`, so `items-start` parents collapse the percent bars.
    ui.stack().children(|ui| {
        let group = ui
            .column()
            .p(12.0)
            .gap(10.0)
            .rounded(RADIUS_XL)
            .border(1.0, cx.tokens.border.alpha(0.6))
            .bg(cx.tokens.card.alpha(0.4));
        // NB: no `overflow_hidden` — cpui `clip` makes an auto-height
        // container ignore content size (scroll semantics), collapsing
        // the group to zero height. Corner bleed is sub-pixel.
        group.children(|ui| {
            for &frac in FRACTIONS.iter().take(rows.min(4)) {
                ui.row().items_center().gap(10.0).children(|ui| {
                    skeleton(ui, cx, 16.0, 16.0, true);
                    skeleton(ui, cx, Sizing::Percent(frac), 14.0, false);
                });
            }
        });
        status_overlay(ui, "Loading");
    });
}

// ---------------------------------------------------------------------------
// issue #937 — the remaining `surfaceLayout.tsx` variants. Manifest
// nodes carry no style props, so muted/mono colors, tracking, divide-y
// hairlines and the `first:border-t-0` exception are approximations —
// recorded diffs. `h2`/`h3` titles emit `Role::Heading` to match the
// Web semantic multiset.

use super::overlay::{label_of, prop_bool, prop_str, surface};
use crate::mount::render_node;

fn body_text(ui: &mut Ui<'_>, s: &str, size: f32, color: cpui::Color, medium: bool) {
    // Tailwind line box — cpui font metrics under-size text-sm/xs.
    ui.column()
        .min_h(super::overlay::type_line_height(size))
        .justify_center()
        .children(|ui| {
            let t = ui.text(s.to_string()).text_size(size).text_color(color);
            drop(if medium { t.font_medium() } else { t });
        });
}

/// `body_text` variant for `SurfaceEmpty`'s `text-center` column: the
/// run claims the container width so wrapping engages and each line
/// centers — `Sizing::Fit` + `Align::Start` otherwise clips long
/// titles/descriptions at the panel edge.
fn centered_body_text(ui: &mut Ui<'_>, s: &str, size: f32, color: cpui::Color, medium: bool) {
    ui.column()
        .w_fill()
        .min_h(super::overlay::type_line_height(size))
        .justify_center()
        .children(|ui| {
            let t = ui
                .text(s.to_string())
                .text_size(size)
                .text_color(color)
                .text_align(cpui::Align::Center)
                .w_fill();
            drop(if medium { t.font_medium() } else { t });
        });
}

/// Text carrying a semantic role (h2/h3 → heading) via a surface
/// overlay, mirroring `dialog.rs`'s title treatment. `fill_w` matches
/// the Web block-level heading that stretches to its container.
fn headed_w(
    ui: &mut Ui<'_>,
    role: Role,
    s: &str,
    size: f32,
    color: cpui::Color,
    medium: bool,
    fill_w: bool,
) {
    surface(ui, role, s, fill_w, false, |ui| {
        body_text(ui, s, size, color, medium);
    });
}

fn title_of(props: &Value) -> String {
    prop_str(props, "title").unwrap_or("").to_string()
}

fn render_children(ui: &mut Ui<'_>, children: &[Node], cx: &mut MountCx) {
    for child in children {
        render_node(ui, child, cx, false);
    }
}

/// `SurfacePanelHeader` — row: title (`text-sm font-medium`, h2) +
/// optional `text-xs` muted description over a right-aligned action
/// slot (manifest `children`).
pub fn render_panel_header(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let title = title_of(props);
    let desc = prop_str(props, "description").map(str::to_string);
    ui.row()
        .w_fill()
        .items_start()
        .justify_between()
        .gap(8.0)
        .children(|ui| {
            // Web: `flex min-w-0 flex-col gap-0.5` — the h2 is a block
            // filling the column, whose width is the widest child
            // (title or description).
            ui.column().gap(2.0).children(|ui| {
                headed_w(
                    ui,
                    Role::Heading,
                    &title,
                    14.0,
                    cx.tokens.foreground,
                    true,
                    true,
                );
                if let Some(d) = &desc {
                    body_text(ui, d, 12.0, cx.tokens.muted_foreground, false);
                }
            });
            if !children.is_empty() {
                ui.row().items_center().gap(4.0).children(|ui| {
                    render_children(ui, children, cx);
                });
            }
        });
}

/// `SurfaceSection` — `flex flex-col gap-2` section: panel header
/// (title/description props) over the body children. The `action`
/// prop slot is not modeled (manifest props are scalars).
pub fn render_section(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let header_props = serde_json::json!({
        "title": props.get("title").cloned().unwrap_or(Value::Null),
        "description": props.get("description").cloned().unwrap_or(Value::Null),
    });
    ui.column().w_fill().gap(8.0).children(|ui| {
        render_panel_header(ui, &header_props, &[], cx);
        render_children(ui, children, cx);
    });
}

/// `SurfaceDetailsSection` — muted `text-2xs` h3 heading row
/// (title + tabular count) over optional description and body;
/// `border-t border-border/60 pt-3` approximated as an always-on
/// hairline (`first:border-t-0` is not statically knowable).
pub fn render_details_section(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let title = title_of(props);
    let count = props.get("count").and_then(Value::as_u64);
    let desc = prop_str(props, "description").map(str::to_string);
    let first = cx.first_element_child;
    ui.column().w_fill().children(|ui| {
        // `first:border-t-0 first:pt-0` — the story root and leading
        // section carry no hairline/top padding on the Web leg.
        if !first {
            ui.row().w_fill().h(1.0).bg(cx.tokens.border.alpha(0.6));
        }
        ui.column()
            .w_fill()
            .gap(8.0)
            .when(!first, |c| c.pt(12.0))
            .children(|ui| {
            ui.row()
                .w_fill()
                .min_h(32.0)
                .items_center()
                .justify_between()
                .gap(8.0)
                .children(|ui| {
                    ui.row()
                        .items_baseline()
                        .gap(6.0)
                        .min_w(0.0)
                        .children(|ui| {
                            // The Web h3 wraps title AND count — its
                            // textContent label is the concatenation,
                            // and its box covers both runs.
                            let label = match count {
                                Some(n) => format!("{title}{n}"),
                                None => title.clone(),
                            };
                            ui.stack().children(|ui| {
                                ui.row()
                                    .items_baseline()
                                    .gap(6.0)
                                    .children(|ui| {
                                        body_text(
                                            ui,
                                            &title,
                                            11.0,
                                            cx.tokens.muted_foreground,
                                            true,
                                        );
                                        if let Some(n) = count {
                                            body_text(
                                                ui,
                                                &n.to_string(),
                                                11.0,
                                                cx.tokens.muted_foreground,
                                                false,
                                            );
                                        }
                                    });
                                ui.canvas(Sizing::FILL, Sizing::FILL)
                                    .aria_role(Role::Heading)
                                    .aria_label(label)
                                    .paint(|_| {});
                            });
                        });
                });
            if let Some(d) = &desc {
                body_text(ui, d, 12.0, cx.tokens.muted_foreground, false);
            }
            render_children(ui, children, cx);
        });
    });
}

/// `SurfaceGroupHeader` — `h-8 px-1` row: `text-xs` title
/// (font-medium foreground) + count, children right-aligned.
pub fn render_group_header(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let title = title_of(props);
    let count = props.get("count").and_then(Value::as_u64);
    ui.row()
        .w_fill()
        .h(32.0)
        .items_center()
        .justify_between()
        .gap(4.0)
        .px(4.0)
        .children(|ui| {
            ui.row().items_center().gap(4.0).children(|ui| {
                body_text(ui, &title, 12.0, cx.tokens.foreground, true);
                if let Some(n) = count {
                    body_text(ui, &n.to_string(), 12.0, cx.tokens.muted_foreground, false);
                }
            });
            if !children.is_empty() {
                ui.row().items_center().gap(4.0).children(|ui| {
                    render_children(ui, children, cx);
                });
            }
        });
}

/// `SurfaceGroup` — `rounded-xl border border-border/60 bg-card/40`
/// container; `divided` inserts a `Separator` hairline between
/// children (the Web `divide-y divide-border/50` analogue).
pub fn render_group(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let divided = prop_bool(props, "divided");
    let el = ui
        .column()
        .w_fill()
        .rounded(RADIUS_XL)
        .border(1.0, cx.tokens.border.alpha(0.6))
        .bg(cx.tokens.card.alpha(0.4));
    // NB: no `overflow_hidden` — cpui `clip` ignores content size on
    // auto-height containers (scroll semantics), collapsing height.
    el.children(|ui| {
        for (i, child) in children.iter().enumerate() {
            if divided && i > 0 {
                // divide-y hairline — a plain 1px row, NOT a Separator
                // component (Web borders emit no semantic node).
                ui.row()
                    .w_fill()
                    .h(1.0)
                    .bg(cx.tokens.border.alpha(0.5))
                    .children(|_| {});
            }
            render_node(ui, child, cx, false);
        }
    });
}

/// `SurfaceRow` — `px-4 py-2.5` (sm viewport) row: optional h3 title
/// (`text-sm font-medium`) + `text-xs` muted description header over
/// children.
pub fn render_row(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let title = prop_str(props, "title").map(str::to_string);
    let desc = prop_str(props, "description").map(str::to_string);
    ui.column()
        .w_fill()
        .px(16.0)
        .py(10.0)
        .gap(2.0)
        .children(|ui| {
            if title.is_some() || desc.is_some() {
                // Web header div is a block — full row width; the h3
                // inside fills it.
                ui.column().w_fill().gap(2.0).children(|ui| {
                    if let Some(t) = &title {
                        headed_w(ui, Role::Heading, t, 14.0, cx.tokens.foreground, true, true);
                    }
                    if let Some(d) = &desc {
                        body_text(ui, d, 12.0, cx.tokens.muted_foreground, false);
                    }
                });
            }
            render_children(ui, children, cx);
        });
}

/// `SurfaceLoadingRow` — a `SurfaceRow` holding a muted `text-sm`
/// `role="status"` line; text comes from `children` or defaults to
/// "Loading…".
pub fn render_loading_row(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let label = {
        let l = label_of(children);
        if l.is_empty() {
            "Loading…".to_string()
        } else {
            l
        }
    };
    let color = cx.tokens.muted_foreground;
    ui.column().w_fill().px(16.0).py(10.0).children(|ui| {
        // Web puts `role="status"` on the `<p>` itself, so the semantic
        // bounds are the text line box — not the padded SurfaceRow.
        surface(ui, Role::Status, &label, true, false, |ui| {
            body_text(ui, &label, 14.0, color, false);
        });
    });
}

/// `SurfaceNote` — `text-xs` status line; `tone` selects the color
/// (muted / destructive / warning / success).
pub fn render_note(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let label = label_of(children);
    if label.is_empty() {
        return;
    }
    let tone = prop_str(props, "tone").unwrap_or("muted");
    let color = match tone {
        "error" => cx.tokens.destructive,
        "warning" => cx.tokens.warning_foreground,
        "success" => cx.tokens.success,
        _ => cx.tokens.muted_foreground,
    };
    body_text(ui, &label, 12.0, color, false);
}

/// `SurfaceEmpty` — centered `px-5 py-8` column: `text-sm font-medium`
/// title + `text-xs` muted description + optional action children.
pub fn render_surface_empty(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let title = title_of(props);
    let desc = prop_str(props, "description").map(str::to_string);
    ui.column()
        .w_fill()
        .items_center()
        .justify_center()
        .px(20.0)
        .py(32.0)
        .children(|ui| {
            ui.column()
                .max_w(288.0)
                .items_center()
                .gap(4.0)
                .children(|ui| {
                    centered_body_text(ui, &title, 14.0, cx.tokens.foreground, true);
                    if let Some(d) = &desc {
                        centered_body_text(ui, d, 12.0, cx.tokens.muted_foreground, false);
                    }
                    if !children.is_empty() {
                        // Web wraps actions in `mt-2` — cpui has no
                        // margins, so the 8px rides as row top padding.
                        ui.row()
                            .items_center()
                            .gap(8.0)
                            .pt(8.0)
                            .children(|ui| {
                                render_children(ui, children, cx);
                            });
                    }
                });
        });
}

/// `MutationFeedback` — classified error in destructive tone,
/// otherwise the muted one-line notice; renders nothing when both
/// props are null.
pub fn render_mutation_feedback(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    if let Some(e) = props.get("error").and_then(Value::as_str) {
        if !e.is_empty() {
            body_text(ui, e, 12.0, cx.tokens.destructive, false);
            return;
        }
    }
    if let Some(n) = props.get("notice").and_then(Value::as_str) {
        if !n.is_empty() {
            body_text(ui, n, 12.0, cx.tokens.muted_foreground, false);
        }
    }
}
