//! CPUI port of `src/components/ui/actions/switch.tsx` (issue #935).
//!
//! Spec source: track `h-[calc(thumb+2px)] w-[calc(thumb*2-2px)]
//! rounded-full p-[2px]`, `data-checked:bg-primary` /
//! `data-unchecked:bg-input`; thumb `size-[calc(thumb-2px)]
//! bg-background` translated `thumb-4px` when checked. `sm:` values
//! apply at the 1440px viewport: default thumb 16 → track 30×18,
//! size="sm" thumb 14 → track 26×16. `mixed` centers the thumb at
//! 70% opacity on the `bg-input` track. `role="switch"`.

use cpui::accesskit::Role;
use cpui::{CursorIcon, Key, Place, Sizing, Ui};
use serde_json::Value;

use super::overlay::{hidden, label_of, prop_bool, prop_str, surface};
use crate::manifest::Node;
use crate::mount::MountCx;

/// `Switch` — boolean toggle control.
pub fn render_switch(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let checked = prop_bool(props, "checked");
    let mixed = prop_bool(props, "mixed");
    let disabled = prop_bool(props, "disabled");
    let size = prop_str(props, "size").unwrap_or("default");
    // sm: breakpoint values: default thumb 16, sm thumb 14.
    let (track_w, track_h, thumb) = if size == "sm" {
        (26.0, 16.0, 12.0)
    } else {
        (30.0, 18.0, 14.0)
    };
    // Web: `aria-label` wins; otherwise the control's text content.
    let label = prop_str(props, "ariaLabel")
        .or_else(|| prop_str(props, "aria-label"))
        .map(str::to_string)
        .unwrap_or_else(|| label_of(children));
    surface(ui, Role::Switch, &label, false, false, |ui| {
        let mut track = ui
            .row()
            .w(track_w)
            .h(track_h)
            .p(2.0)
            .rounded_full()
            .items_center();
        track = if mixed || !checked {
            track.bg(t.input)
        } else {
            track.bg(t.primary)
        };
        if mixed {
            track = track.justify_center();
        } else if checked {
            track = track.justify_end();
        }
        if disabled {
            track = track.opacity(0.64);
        }
        track.children(|ui| {
            let mut th = ui
                .column()
                .w(thumb)
                .h(thumb)
                .rounded_full()
                .bg(t.background);
            if mixed {
                th = th.opacity(0.7);
            }
            drop(th);
        });
        // Interaction surface: full-size canvas over the track. No
        // aria_* props → `described` stays false and the canvas emits
        // no AX node, so the `Role::Switch` stack remains the only
        // semantic node (the Web leg's hidden checkbox stays the
        // 1×1 `hidden` surrogate below). `eventId` follows the Button
        // convention — `click:{label}:{eventId}` (issue #1006).
        let canvas = ui
            .canvas(Sizing::FILL, Sizing::FILL)
            .keys(&[Key::Space, Key::Enter])
            .paint(|_| {});
        if !disabled {
            if canvas.hovered() {
                ui.set_cursor(CursorIcon::Pointer);
            }
            let activated = canvas.clicked()
                || ui.key_pressed_on(&canvas, Key::Space)
                || ui.key_pressed_on(&canvas, Key::Enter);
            if activated {
                match props.get("eventId").and_then(Value::as_str) {
                    Some(id) if !id.is_empty() => {
                        cx.events.push(format!("click:{label}:{id}"));
                    }
                    _ => cx.events.push(format!("click:{label}")),
                }
            }
        }
    });
    // Base UI renders a visually-hidden checkbox input per switch.
    // Inside a dialog popup the Web node is `position:absolute`
    // against the `relative` popup → popup content origin; the popup
    // emits it as a stack child (`popup_hidden_count`). Elsewhere it
    // parks at the window origin like the Web `sr-only` node.
    if cx.in_dialog_popup {
        cx.popup_hidden_count += 1;
    } else {
        ui.overlay(Place::Exact(0.0, 0.0))
            .children(|ui| hidden(ui, Role::TextInput, ""));
    }
}
