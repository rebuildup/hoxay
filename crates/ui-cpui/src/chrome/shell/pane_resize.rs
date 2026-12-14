use cpui::{CursorIcon, Key, Rect, Sizing, Ui, accesskit::Role};
use protocol_codec::{PaneLayoutSnapshot, PaneLayoutSplit};
use serde_json::{Value, json};

use super::{PANE_GAP, pane_axis};

const MIN_RATIO: f32 = 0.1;
const MAX_RATIO: f32 = 0.9;

pub(super) struct Drag {
    machine: String,
    layout: PaneLayoutSnapshot,
    split_id: String,
    frame: (f32, f32),
    origin: f32,
}

struct Divider<'a> {
    id: &'a str,
    path: Vec<bool>,
    horizontal: bool,
    rect: Rect,
    span: f32,
    ratio: f32,
}

impl Divider<'_> {
    fn axis(&self, (x, y): (f32, f32)) -> f32 {
        if self.horizontal { x } else { y }
    }

    fn ratio_at(&self, origin: f32, point: (f32, f32)) -> f32 {
        (self.ratio + (self.axis(point) - origin) / self.span).clamp(MIN_RATIO, MAX_RATIO)
    }
}

fn divider<'a>(
    area: (f64, f64),
    (frame_w, frame_h): (f32, f32),
    split: &'a PaneLayoutSplit,
) -> Option<Divider<'a>> {
    let id = split.id.as_deref()?;
    // herdr v0.9.x encodes the layout tree path in split_<index>_<root|bits>.
    let (index, bits) = id.strip_prefix("split_")?.split_once('_')?;
    index.parse::<usize>().ok()?;
    let path = if bits == "root" {
        Vec::new()
    } else {
        if bits.is_empty() {
            return None;
        }
        bits.bytes()
            .map(|bit| match bit {
                b'0' => Some(false),
                b'1' => Some(true),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?
    };
    let rect = split.rect.as_ref()?;
    let x = rect.x.as_ref()?.as_f64()?;
    let y = rect.y.as_ref()?.as_f64()?;
    let w = rect.width.as_ref()?.as_f64()?;
    let h = rect.height.as_ref()?.as_f64()?;
    let ratio = split.ratio.as_ref()?.as_f64()? as f32;
    if w <= 0.0 || h <= 0.0 || !(MIN_RATIO..=MAX_RATIO).contains(&ratio) {
        return None;
    }
    let (area_w, area_h) = area;
    let half = PANE_GAP / 2.0;
    let (horizontal, rect, span) = match split.direction.as_deref()? {
        "right" => {
            let (top, height) = pane_axis(y / area_h, h / area_h, frame_h);
            let split_at = f64::from((w as f32 * ratio).round());
            if !(0.0 < split_at && split_at < w) {
                return None;
            }
            let middle = ((x + split_at) / area_w) as f32 * frame_w;
            (
                true,
                Rect::new(middle - half, top, PANE_GAP, height),
                (w / area_w) as f32 * frame_w,
            )
        }
        "down" => {
            let (left, width) = pane_axis(x / area_w, w / area_w, frame_w);
            let split_at = f64::from((h as f32 * ratio).round());
            if !(0.0 < split_at && split_at < h) {
                return None;
            }
            let middle = ((y + split_at) / area_h) as f32 * frame_h;
            (
                false,
                Rect::new(left, middle - half, width, PANE_GAP),
                (h / area_h) as f32 * frame_h,
            )
        }
        _ => return None,
    };
    if rect.w <= 0.0 || rect.h <= 0.0 || !span.is_finite() || span <= PANE_GAP {
        return None;
    }
    Some(Divider {
        id,
        path,
        horizontal,
        rect,
        span,
        ratio,
    })
}

pub(super) fn draw(
    ui: &mut Ui<'_>,
    machine: &str,
    layout: &PaneLayoutSnapshot,
    frame: (f32, f32),
    drag: &mut Option<Drag>,
    mut resize: impl FnMut(Value),
) {
    let (Some(tab_id), Some(area), Some(splits)) = (&layout.tab_id, &layout.area, &layout.splits)
    else {
        *drag = None;
        return;
    };
    let (Some(w), Some(h)) = (
        area.width.as_ref().and_then(serde_json::Number::as_f64),
        area.height.as_ref().and_then(serde_json::Number::as_f64),
    ) else {
        *drag = None;
        return;
    };
    let point = ui.input().pointer;
    if w <= 0.0 || h <= 0.0 || layout.zoomed == Some(true) {
        *drag = None;
        return;
    }
    let cancelled = ui.input().cancel
        || ui.key_pressed(Key::Escape)
        || drag.as_ref().is_some_and(|held| {
            point.is_none()
                || held.machine != machine
                || held.layout != *layout
                || held.frame != frame
        });
    let mut held = drag.take().filter(|_| !cancelled);
    let mut next = None;
    for split in splits {
        let Some(handle) = divider((w, h), frame, split) else {
            continue;
        };
        let (back, forward, cursor, label) = if handle.horizontal {
            (
                Key::Left,
                Key::Right,
                CursorIcon::ResizeHorizontal,
                "Resize panes left or right",
            )
        } else {
            (
                Key::Up,
                Key::Down,
                CursorIcon::ResizeVertical,
                "Resize panes up or down",
            )
        };
        let rect = handle.rect;
        let ((response, preview), _) = ui.key((machine, tab_id, handle.id), |ui| {
            ui.stack()
                .w(rect.w)
                .h(rect.h)
                .offset(rect.x, rect.y)
                .children_with_response(|ui| {
                    let response = ui
                        .canvas(Sizing::FILL, Sizing::FILL)
                        .keys(&[back, forward])
                        .aria_role(Role::Splitter)
                        .aria_label(label)
                        .aria_range(
                            f64::from(handle.ratio),
                            f64::from(MIN_RATIO),
                            f64::from(MAX_RATIO),
                        )
                        .paint(|_| {});
                    let active = held.as_ref().filter(|held| held.split_id == handle.id);
                    if response.hovered() || response.focused() || active.is_some() {
                        let mut guide = if handle.horizontal {
                            Rect::new(rect.w / 2.0 - 0.5, 0.0, 1.0, rect.h)
                        } else {
                            Rect::new(0.0, rect.h / 2.0 - 0.5, rect.w, 1.0)
                        };
                        if let (Some(active), Some(point)) = (active, point) {
                            let delta = (handle.ratio_at(active.origin, point) - handle.ratio)
                                * handle.span;
                            if handle.horizontal {
                                guide.x += delta;
                            } else {
                                guide.y += delta;
                            }
                        }
                        (response, Some(guide))
                    } else {
                        (response, None)
                    }
                })
        });
        if let Some(guide) = preview {
            let color = super::tokens(ui.theme().is_dark()).primary.alpha(0.6);
            ui.stack()
                .w(guide.w)
                .h(guide.h)
                .offset(rect.x + guide.x, rect.y + guide.y)
                .children(|ui| {
                    ui.decorative_drawing(guide.w, guide.h, |painter| {
                        painter.rounded(Rect::new(0.0, 0.0, guide.w, guide.h), 0.0, color);
                    });
                });
        }
        let mut changed = None;
        if held.as_ref().is_some_and(|held| held.split_id == handle.id) {
            let active = held.take().expect("held divider");
            ui.set_cursor(cursor);
            if ui.input().down {
                next = Some(active);
            } else if let Some(point) = point.filter(|_| ui.input().released) {
                changed = Some(handle.ratio_at(active.origin, point));
            }
        } else if !cancelled && held.is_none() && next.is_none() {
            if response.hovered() {
                ui.set_cursor(cursor);
            }
            if let Some(point) = point.filter(|_| ui.input().pressed && response.pressed()) {
                ui.focus(&response);
                next = Some(Drag {
                    machine: machine.into(),
                    layout: layout.clone(),
                    split_id: handle.id.into(),
                    frame,
                    origin: handle.axis(point),
                });
            } else {
                let forward = i32::from(ui.key_pressed_on(&response, forward));
                let back = i32::from(ui.key_pressed_on(&response, back));
                if forward != back {
                    let step = if ui.input().shift { 0.1 } else { 0.02 };
                    changed = Some(
                        (handle.ratio + step * (forward - back) as f32).clamp(MIN_RATIO, MAX_RATIO),
                    );
                }
            }
        }
        if let Some(ratio) = changed.filter(|ratio| (*ratio - handle.ratio).abs() > f32::EPSILON) {
            resize(json!({ "tab_id": tab_id, "path": handle.path, "ratio": ratio }));
        }
    }
    *drag = next;
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    struct App {
        layout: PaneLayoutSnapshot,
        drag: Option<Drag>,
        requests: Vec<Value>,
    }

    impl cpui::App for App {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.stack().w(400.0).h(300.0).children(|ui| {
                draw(
                    ui,
                    "local",
                    &self.layout,
                    (400.0, 300.0),
                    &mut self.drag,
                    |params| {
                        self.requests.push(params);
                    },
                );
            });
        }
    }

    #[test]
    fn divider_rounds_cell_boundaries_like_herdr() {
        let split = serde_json::from_value(json!({
            "id":"split_0_root","direction":"right","ratio":0.35,
            "rect":{"x":0,"y":0,"width":30,"height":1}
        }))
        .unwrap();
        let handle = divider((30.0, 40.0), (300.0, 400.0), &split).unwrap();
        assert_eq!(handle.rect.x, 106.0, "herdr rounds 10.5 cells up to 11");
        assert!(
            handle.rect.h > 0.0,
            "a single-row split has a usable divider"
        );
    }

    #[test]
    fn dragging_a_nested_divider_sends_one_tab_scoped_resize_and_cancels_on_layout_change() {
        let mut app = App {
            layout: serde_json::from_value(json!({
                "tab_id":"t1", "area":{"width":120,"height":40},
                "splits":[
                    {"id":"split_0_root","direction":"right","ratio":0.6,
                        "rect":{"x":0,"y":0,"width":120,"height":40}},
                    {"id":"split_1_1","direction":"down","ratio":0.5,
                        "rect":{"x":72,"y":0,"width":48,"height":40}}
                ]
            }))
            .unwrap(),
            drag: None,
            requests: Vec::new(),
        };
        let mut target =
            cpui::Offscreen::with_fonts(400.0, 300.0, 1.0, &cpui::FontSet::default()).unwrap();
        let mut ctx = cpui::Context::new(crate::story_app::cpui_theme(true));
        ctx.frame(&mut target, &mut app);

        for (y, pressed, down, released) in [
            (150.0, true, true, false),
            (180.0, false, true, false),
            (210.0, false, false, true),
        ] {
            ctx.inject_input(|input| {
                input.pointer = Some((310.0, y));
                input.pressed = pressed;
                input.down = down;
                input.released = released;
            });
            ctx.frame(&mut target, &mut app);
            if down {
                assert!(app.drag.is_some());
                assert!(app.requests.is_empty());
            }
        }
        assert!(app.drag.is_none());
        assert_eq!(app.requests.len(), 1);
        let request = &app.requests[0];
        assert_eq!(request["tab_id"], "t1");
        assert_eq!(request["path"], json!([true]));
        assert!((request["ratio"].as_f64().unwrap() - 0.7).abs() < 1.0e-6);

        ctx.inject_input(|input| {
            input.pointer = Some((240.0, 80.0));
            input.pressed = true;
            input.down = true;
        });
        ctx.frame(&mut target, &mut app);
        assert!(app.drag.is_some());
        app.layout.tab_id = Some("t2".into());
        ctx.inject_input(|input| {
            input.pointer = Some((300.0, 80.0));
            input.down = false;
            input.released = true;
        });
        ctx.frame(&mut target, &mut app);
        assert!(app.drag.is_none());
        assert_eq!(app.requests.len(), 1);
    }
}
