use cpui::accesskit::Role;
use cpui::{App, Context, Offscreen, Sizing, Theme, Ui};

struct T;
impl App for T {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.stack().children(|ui| {
            ui.row()
                .h(32.0)
                .px(11.0)
                .gap(8.0)
                .rounded(8.0)
                .bg(cpui::Color::hex(0x3366ff))
                .items_center()
                .children(|ui| {
                    ui.text("Default").text_color(cpui::Color::hex(0xffffff));
                });
            ui.canvas(Sizing::FILL, Sizing::FILL)
                .aria_role(Role::Button)
                .aria_label("Default")
                .paint(|_| {});
        });
    }
}

fn main() -> Result<(), cpui::Error> {
    let mut ctx = Context::new(Theme::dark());
    let mut off = Offscreen::new(400.0, 200.0, 1.0)?;
    let mut app = T;
    ctx.frame(&mut off, &mut app);
    for (id, n) in &ctx.accessibility().nodes {
        let b = n.bounds().unwrap_or_default();
        println!("{:?} role={:?} label={:?} bounds=({:.1},{:.1})-({:.1},{:.1})", id, n.role(), n.label(), b.x0, b.y0, b.x1, b.y1);
    }
    Ok(())
}
