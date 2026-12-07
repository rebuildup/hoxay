//! CPUI port of `src/shell/part02/TabStrip.tsx` (issue #939) — the
//! `TabStripFixture` story mount: the static subset of the workspace
//! tab strip.
//!
//! Spec source: outer `div.flex.min-w-11.flex-1.items-center.gap-1`
//! (hairline `h-4 w-px bg-border/60` + `overflow-x-auto` scroller
//! `gap-1`) > per-tab `ContextMenuTrigger` div > `data-slot="tab-item"`
//! pill (`relative flex min-w-0 shrink-0 items-center gap-1.5
//! rounded-md px-2 py-1 pe-7 text-sm`; selected adds `bg-accent
//! font-medium text-foreground inset-ring-1 inset-ring-border`,
//! inactive `text-muted-foreground`) > label `<button>`
//! (`flex min-w-0 items-center gap-1.5`, `AgentIdentityIcon sm` +
//! `max-w-40 truncate` label) + absolutely-positioned close
//! `Button size="icon-xs" variant="ghost" aria-label="Close tab"`
//! (`size-7 sm:size-6` → 24px at the 1440px story viewport, `XIcon
//! size-3`) + trailing `HeaderIconButton` (`Button icon-sm` → 28px,
//! `PlusIcon size-4`, `aria-label="New tab"`).
//!
//! CPUI 0.1.2 has no absolute positioning, so the close affordance is
//! an in-flow last child: `pe-7` (28px reserved) becomes
//! `gap(2) + 24px button + pr(2)`, which reproduces the Web pill
//! width (`8 + label + 28`) and the close button's bounds. Pill
//! `py-1` becomes `py-2` because the in-flow 24px close (vs the Web's
//! out-of-flow overlay) would otherwise grow the pill to 32px; the
//! label row keeps its own 20px `text-sm` line box so both semantic
//! nodes land on the Web bounds.
//!
//! Not ported (recorded diffs): HTML5 drag-reorder + drop indicator,
//! `ContextMenu` popup (closed state renders no semantic nodes on
//! either leg), inline-rename `<input>` state (the fixture prop exists
//! on the Web side; the CPUI mount renders the label button — the
//! `textbox` node is a recorded diff), scroll-edge overflow mask +
//! `overflow-x-auto` scrolling, hover-reveal close gating (the CPUI
//! close is always painted — the Web reveals it on the active tab and
//! on hover/focus elsewhere; visibility gating is a recorded diff),
//! `requestFocusHandoff`/rpc dispatch (the fixture stubs them; clicks
//! land in `MountCx.events`), label `truncate` at `max-w-40` (no text
//! truncation — recorded diff), `has-[>button:focus-visible]` ring,
//! `inset-ring` (approximated by the accent fill + 1px border).

use cpui::accesskit::Role;
use cpui::{IconName, Key, Painter, Rect, Sizing, Ui};
use serde_json::{json, Value};

use crate::manifest::Node;
use crate::mount::MountCx;

use super::agent_status;
use super::overlay::prop_str;

/// `text-sm` line box — Tailwind `text-sm` is 14px/20px.
const LINE_H: f32 = 20.0;
const CLOSE_BOX: f32 = 24.0; // icon-xs → size-7 sm:size-6
const NEW_TAB_BOX: f32 = 28.0; // icon-sm → size-8 sm:size-7

/// Semantic button surface: `build` renders the visible content and
/// the full-size canvas carries role/label plus Space/Enter/click
/// dispatch (`click:{label}` into `MountCx.events` — the fixture rpc
/// is a noop on the Web leg, so events are evidence-only).
fn button_surface(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    role: Role,
    label: &str,
    build: impl FnOnce(&mut Ui<'_>, &mut MountCx),
) {
    ui.stack().children(|ui| {
        build(ui, cx);
        let canvas = ui
            .canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(role)
            .aria_label(label.to_string())
            .keys(&[Key::Space, Key::Enter])
            .paint(|_| {});
        if canvas.clicked()
            || ui.key_pressed_on(&canvas, Key::Space)
            || ui.key_pressed_on(&canvas, Key::Enter)
        {
            cx.events.push(format!("click:{label}"));
        }
    });
}

/// Ghost icon button (`Button variant="ghost"`): `size`px box,
/// centered `glyph`px icon, `aria-label`, click → event. The Web
/// ghost hover is `bg-accent`; the icon keeps `muted-foreground`
/// (hover brightening to `foreground` is a recorded diff).
fn icon_button(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    label: &str,
    size: f32,
    glyph: f32,
    paint_glyph: impl Fn(&mut Painter) + 'static,
) {
    let accent = cx.tokens.accent;
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    ui.stack().children(|ui| {
        let row = ui
            .row()
            .w(size)
            .h(size)
            .items_center()
            .justify_center()
            .rounded(8.0) // --control-radius
            .hover(move |s| s.bg(accent));
        row.children(|ui| {
            ui.canvas(glyph, glyph).paint(move |p| {
                if !suppressed {
                    paint_glyph(p);
                }
            });
        });
        let canvas = ui
            .canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(Role::Button)
            .aria_label(label.to_string())
            .keys(&[Key::Space, Key::Enter])
            .paint(|_| {});
        if canvas.clicked()
            || ui.key_pressed_on(&canvas, Key::Space)
            || ui.key_pressed_on(&canvas, Key::Enter)
        {
            cx.events.push(format!("click:{label}"));
        }
    });
}

/// One tab pill: `data-slot="tab-item"` container + label button +
/// in-flow close affordance (module docs carry the bounds math).
fn tab_pill(ui: &mut Ui<'_>, cx: &mut MountCx, label: &str, status: &str, selected: bool) {
    let t = cx.tokens;
    let accent = t.accent;
    let mut pill = ui
        .row()
        .items_center()
        .gap(2.0)
        .rounded(6.0) // rounded-md = --radius(8) - 2
        .pl(8.0) // px-2
        .pr(2.0) // close sits 2px off the edge (right-0.5)
        .py(2.0) // py-1 adjusted for the in-flow close (module docs)
        .hover(move |s| s.bg(accent));
    if selected {
        // `bg-accent font-medium text-foreground inset-ring-1
        // inset-ring-border` — inset ring approximated by a 1px border.
        pill = pill.bg(accent).border(1.0, t.border);
    }
    pill.children(|ui| {
        // Label `<button>` — `AgentIdentityIcon sm` + label span on a
        // 20px `text-sm` line box; `max-w-40 truncate` is a diff.
        button_surface(ui, cx, Role::Button, label, |ui, cx| {
            let fg = if selected {
                t.foreground
            } else {
                t.muted_foreground
            };
            let icon_props = json!({
                "agent": Value::Null,
                "status": status,
                "size": "sm",
            });
            ui.row().h(LINE_H).items_center().gap(6.0).children(|ui| {
                agent_status::render_identity(ui, &icon_props, &[], cx);
                let el = ui.text(label.to_string()).text_size(14.0).text_color(fg);
                drop(if selected { el.font_medium() } else { el });
            });
        });
        // Close `Button size="icon-xs" variant="ghost"` — 24px box,
        // `XIcon size-3` glyph, `aria-label="Close tab"`.
        let muted = t.muted_foreground;
        icon_button(ui, cx, "Close tab", CLOSE_BOX, 12.0, move |p| {
            p.icon(IconName::Close, Rect::new(0.0, 0.0, 12.0, 12.0), muted);
        });
    });
}

/// `TabStripFixture` — hairline + tab pills + new-tab affordance.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let border = t.border;
    let active = prop_str(props, "activeTabId").unwrap_or("").to_string();

    ui.row()
        .min_w(44.0) // min-w-11
        .w_fill() // flex-1
        .items_center()
        .gap(4.0) // gap-1
        .children(|ui| {
            // Hairline: `h-4 w-px bg-border/60`.
            ui.container(cpui::Style::default().w(1.0).h(16.0))
                .bg(border.alpha(0.6))
                .children(|_| {});
            // Scroller: `min-w-0 items-center gap-1 overflow-x-auto`.
            // No scroll container / overflow mask (recorded diff).
            ui.row().min_w(0.0).items_center().gap(4.0).children(|ui| {
                for (i, tab) in props
                    .get("tabs")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[])
                    .iter()
                    .enumerate()
                {
                    let id = tab.get("tab_id").and_then(Value::as_str).unwrap_or("");
                    // `t.label || `Tab ${t.number}``; the fixture
                    // defaults `number` to the 1-based index.
                    let label = tab
                        .get("label")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| {
                            format!(
                                "Tab {}",
                                tab.get("number")
                                    .and_then(Value::as_u64)
                                    .unwrap_or(i as u64 + 1)
                            )
                        });
                    let status = tab
                        .get("agent_status")
                        .and_then(Value::as_str)
                        .unwrap_or("idle");
                    tab_pill(ui, cx, &label, status, id == active.as_str());
                }
            });
            // `HeaderIconButton` new-tab: `Button icon-sm` 28px ghost +
            // `PlusIcon size-4`, `aria-label="New tab"`.
            let muted = t.muted_foreground;
            icon_button(ui, cx, "New tab", NEW_TAB_BOX, 16.0, move |p| {
                p.icon(IconName::Plus, Rect::new(0.0, 0.0, 16.0, 16.0), muted);
            });
        });
}
