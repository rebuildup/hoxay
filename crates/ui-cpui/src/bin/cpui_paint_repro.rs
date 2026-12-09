//! Minimal real-window repro for the deferred-paint investigation
//! (#1015): does `ui.canvas().paint()` / `ui.custom` composite on a real
//! window? Renders normal text plus deferred draws in distinct colors.

use cpui::{App, Frame, Rect, Ui};

struct Repro {
    split: f32,
    ticks: u64,
    ticker_started: bool,
}

impl App for Repro {
    fn paint(&mut self, _tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        frame.rect(
            Rect::new(rect.x + 10.0, rect.y + 10.0, 180.0, 40.0),
            cpui::Color::hex(0xFF0000),
        );
        if let Some(pf) =
            ui_cpui::terminal::style::parse_font_spec("16px Menlo", cpui::FontKind::Mono)
        {
            frame.text(
                pf.font,
                (rect.x + 20.0, rect.y + 35.0),
                "TERMINAL-LIKE TEXT",
                cpui::Color::hex(0xFFFFFF),
                frame.bounds(),
            );
        }
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        // Force continuous repaints so the damage/partial-paint path
        // runs every frame like the product ticker does.
        self.ticks += 1;
        if !self.ticker_started {
            self.ticker_started = true;
            let waker = ui.waker();
            std::thread::spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_millis(50));
                waker.wake();
            });
        }
        ui.text(format!("tick {}", self.ticks))
            .text_color(cpui::Color::hex(0xFFFFFF));
        ui.canvas(200.0, 60.0).paint(|p| {
            p.rounded(
                Rect::new(0.0, 0.0, 200.0, 60.0),
                0.0,
                cpui::Color::hex(0x00FF00),
            );
        });
        ui.stack().w(600.0).h(400.0).children(|ui| {
            let (id, resp) = ui
                .column()
                .w(560.0)
                .h(360.0)
                .offset(20.0, 20.0)
                .overflow_hidden()
                .children_with_response(|ui| {
                    ui.custom(
                        1u32,
                        cpui::Sizing::FILL,
                        cpui::Sizing::FILL,
                        cpui::CustomOptions::new().opaque(),
                    );
                });
            let _ = (id, resp);
        });
    }
}

fn main() -> Result<(), cpui::Error> {
    let options = cpui::Options::new("cpui-repro").size(800.0, 600.0);
    #[cfg(target_os = "macos")]
    let options = options.title_bar(cpui::TitleBarStyle::HiddenInset {
        traffic_light_position: Some((16.0, 19.0)),
    });
    cpui::run(
        options,
        Repro {
            split: 200.0,
            ticks: 0,
            ticker_started: false,
        },
    )
}
