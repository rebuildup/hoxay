use cpui::{App, Color, Context, CustomOptions, Frame, Offscreen, Rect, Style, Theme, Ui};

const BAND: Rect = Rect::new(0.0, 0.0, 64.0, 12.0);

struct Surface {
    key: u32,
    revision: u64,
    opacity: f32,
}

impl App for Surface {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.container(Style::default().opacity(self.opacity))
            .children(|ui| {
                ui.custom(
                    self.key,
                    64,
                    48,
                    CustomOptions::new()
                        .revision(self.revision)
                        .damage_rects(vec![BAND]),
                );
            });
    }

    fn paint(&mut self, key: u32, frame: &mut Frame<'_>, rect: Rect) {
        let base = match key {
            0 => Color::hex(0x11cc66),
            _ => Color::hex(0x4455ee),
        };
        frame.rect(rect, base);
        if self.revision > 0 {
            frame.rect(
                Rect::new(rect.x, rect.y, BAND.w, BAND.h),
                Color::hex(0x33ee99),
            );
        }
    }
}

fn compare_repaint(before: Surface, mut after: Surface, scale: f32, buffers: usize) -> f32 {
    let mut theme = Theme::dark();
    theme.motion = 0.0;
    let mut partial = Offscreen::new(240.0, 96.0, scale)
        .unwrap()
        .with_buffers(buffers);
    let mut full = Offscreen::new(240.0, 96.0, scale).unwrap();
    let mut partial_context = Context::new(theme);
    let mut full_context = Context::new(theme);
    let mut before = before;
    for _ in 0..buffers {
        partial.invalidate();
        partial_context.frame(&mut partial, &mut before);
    }
    let out = partial_context.frame(&mut partial, &mut after);
    full_context.frame(&mut full, &mut after);
    let mismatch = partial
        .snapshot()
        .pixels
        .iter()
        .zip(&full.snapshot().pixels)
        .filter(|(actual, expected)| actual != expected)
        .count();
    assert_eq!(mismatch, 0, "scale={scale}, buffers={buffers}");
    assert!(out.drawn && out.damaged > 0.0);
    out.damaged
}

#[test]
fn custom_damage_limits_a_content_revision_to_its_band() {
    for scale in [1.0, 1.25, 2.0] {
        for buffers in [1, 3] {
            let before = Surface {
                key: 0,
                revision: 0,
                opacity: 1.0,
            };
            let after = Surface {
                key: 0,
                revision: 1,
                opacity: 1.0,
            };
            assert_eq!(
                compare_repaint(before, after, scale, buffers),
                BAND.w * BAND.h
            );
        }
    }
}

#[test]
fn replacing_a_custom_surface_damages_its_full_bounds() {
    for scale in [1.0, 1.25, 2.0] {
        for buffers in [1, 3] {
            let before = Surface {
                key: 0,
                revision: 1,
                opacity: 1.0,
            };
            let after = Surface {
                key: 1,
                revision: 1,
                opacity: 1.0,
            };
            assert!(compare_repaint(before, after, scale, buffers) > BAND.w * BAND.h);
        }
    }
}

#[test]
fn changing_custom_surface_opacity_damages_its_full_bounds() {
    for scale in [1.0, 1.25, 2.0] {
        for buffers in [1, 3] {
            let before = Surface {
                key: 0,
                revision: 1,
                opacity: 1.0,
            };
            let after = Surface {
                key: 0,
                revision: 1,
                opacity: 0.5,
            };
            assert!(compare_repaint(before, after, scale, buffers) > BAND.w * BAND.h);
        }
    }
}
