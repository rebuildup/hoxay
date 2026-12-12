//! Real-window leg of the CPUI spike (#910): verifies `cpui::run` opens a
//! native window on macOS. Run: `cargo run --release --bin window`.

use cpui::{App, Options, Ui};

struct Win {
    n: u32,
}

impl App for Win {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column().p(24).gap(12).children(|ui| {
            ui.heading("CPUI window spike");
            ui.text("日本語テキスト 🎉").muted();
            if ui.button(format_args!("count {}", self.n)).clicked() {
                self.n += 1;
            }
        });
    }
}

fn main() -> Result<(), cpui::Error> {
    cpui::run(Options::new("cpui-spike-window"), Win { n: 0 })
}
