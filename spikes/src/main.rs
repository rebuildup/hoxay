//! CPUI spike (#910): offscreen render + input injection + a11y tree dump + pixel snapshot + perf.

use cpui::accesskit::{Node, Role};
use cpui::{App, Color, Context, Key, Offscreen, Rect, Sizing, Theme, Ui};
use std::time::Instant;

const COLS: usize = 40;
const ROWS: usize = 12;

struct Spike {
    count: u32,
    agree: bool,
    name: String,
    sent: u32,
}

impl App for Spike {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column().w_fill().p(24).gap(14).children(|ui| {
            ui.heading("CPUI spike — hoxay #910");
            ui.text("日本語テキストと絵文字🎉のシェイピング確認: 変換中文字カーソル")
                .muted();
            ui.row().gap(8).children(|ui| {
                if ui
                    .button(format_args!("Clicked {}", self.count))
                    .primary()
                    .clicked()
                {
                    self.count += 1;
                }
                ui.checkbox(&mut self.agree, "Got it");
            });
            ui.row().w_fill().gap(8).children(|ui| {
                let input = ui.text_input(&mut self.name);
                let submitted = input.placeholder("Type here; IME works").submitted();
                if ui.button("Send").clicked() || submitted {
                    self.sent += 1;
                }
            });
            ui.text(format_args!("Text: {} (sent {} times)", self.name, self.sent))
                .muted();

            // Fake terminal cell grid: bg rect per cell + styled text runs.
            let cell_w = 9.0_f32;
            let cell_h = 18.0_f32;
            ui.canvas(Sizing::Fixed(COLS as f32 * cell_w), Sizing::Fixed(ROWS as f32 * cell_h))
                .paint(move |p| {
                    let (w, h) = p.size();
                    p.rect(Rect::new(0.0, 0.0, w, h), Color::hex(0x101418));
                    p.opaque();
                    for r in 0..ROWS {
                        for c in 0..COLS {
                            // deterministic pseudo-content
                            let ch = ((r * 7 + c * 13 + r * c) % 95 + 32) as u8 as char;
                            let fg = if (r + c) % 11 == 0 {
                                Color::hex(0xe06c75)
                            } else {
                                Color::hex(0xd7dce2)
                            };
                            let bg = if r == 5 && c == 10 {
                                Color::hex(0xd7dce2) // cursor cell
                            } else {
                                Color::hex(0x101418)
                            };
                            let rect = Rect::new(
                                c as f32 * cell_w,
                                r as f32 * cell_h,
                                cell_w,
                                cell_h,
                            );
                            p.rect(rect, bg);
                            let text = ch.to_string();
                            let color = if r == 5 && c == 10 {
                                Color::hex(0x101418)
                            } else {
                                fg
                            };
                            p.text(
                                cpui::Font::ui(13.0),
                                (c as f32 * cell_w + 1.0, r as f32 * cell_h + 14.0),
                                &text,
                                color,
                            );
                        }
                    }
                    // CJK + emoji row inside grid
                    p.text(
                        cpui::Font::ui(13.0),
                        (4.0, 8.0 * cell_h + 14.0),
                        "日本語🎉 combined",
                        Color::hex(0x56b6c2),
                    );
                });
        });
    }
}

fn dump_tree(ctx: &Context, tag: &str) {
    let nodes: Vec<(cpui::accesskit::NodeId, Node)> = ctx.accessibility().nodes.clone();
    println!("== a11y tree: {tag} ({} nodes) ==", nodes.len());
    for (id, n) in &nodes {
        let b = n.bounds().unwrap_or_default();
        println!(
            "  {:?} role={:?} label={:?} bounds=({:.0},{:.0})-({:.0},{:.0})",
            id,
            n.role(),
            n.label(),
            b.x0, b.y0, b.x1, b.y1
        );
    }
}

fn snapshot_ppm(off: &Offscreen, path: &str) {
    let snap = off.snapshot();
    let (w, h) = (snap.width as usize, snap.height as usize);
    let mut f = std::fs::File::create(path).unwrap();
    use std::io::Write;
    write!(f, "P6\n{} {}\n255\n", w, h).unwrap();
    for px in &snap.pixels {
        let a = (*px >> 24) & 0xff;
        let r = (*px >> 16) & 0xff;
        let g = (*px >> 8) & 0xff;
        let b = *px & 0xff;
        // composite over white for opaque-ish preview
        let (r, g, b): (u8, u8, u8) = if a == 255 {
            (r as u8, g as u8, b as u8)
        } else {
            let a = a as u32;
            (
                ((r as u32 * a + 255 * (255 - a)) / 255) as u8,
                ((g as u32 * a + 255 * (255 - a)) / 255) as u8,
                ((b as u32 * a + 255 * (255 - a)) / 255) as u8,
            )
        };
        f.write_all(&[r, g, b]).unwrap();
    }
}

fn click(ctx: &mut Context, off: &mut Offscreen, app: &mut Spike, at: (f32, f32)) {
    ctx.input.pointer = Some(at);
    (ctx.input.pressed, ctx.input.down) = (true, true);
    ctx.frame(off, app);
    (ctx.input.released, ctx.input.down) = (true, false);
    ctx.frame(off, app);
}

fn main() -> Result<(), cpui::Error> {
    let out = std::env::args().nth(1).unwrap_or_else(|| "/tmp/cpui-spike".into());
    std::fs::create_dir_all(&out).unwrap();

    let theme = Theme {
        motion: 0.0,
        ..Theme::dark()
    };
    let mut ctx = Context::new(theme);
    let mut off = Offscreen::new(800.0, 700.0, 2.0)?;
    let mut app = Spike {
        count: 0,
        agree: false,
        name: String::new(),
        sent: 0,
    };

    ctx.frame(&mut off, &mut app);
    dump_tree(&ctx, "initial");
    snapshot_ppm(&off, &format!("{out}/frame1.ppm"));

    // click the primary button — find its node bounds
    let nodes: Vec<(cpui::accesskit::NodeId, Node)> = ctx.accessibility().nodes.clone();
    let btn = nodes
        .iter()
        .find(|(_, n)| n.label().map(|l| l.contains("Clicked")).unwrap_or(false))
        .map(|(_, n)| n.bounds().unwrap())
        .expect("button node");
    let cx = ((btn.x0 + btn.x1) / 2.0) as f32;
    let cy = ((btn.y0 + btn.y1) / 2.0) as f32;
    println!("clicking button at ({cx},{cy})");
    click(&mut ctx, &mut off, &mut app, (cx, cy));
    dump_tree(&ctx, "after-click");
    snapshot_ppm(&off, &format!("{out}/frame2.ppm"));

    // type text into the input (find text field node)
    let nodes: Vec<(cpui::accesskit::NodeId, Node)> = ctx.accessibility().nodes.clone();
    for (_, n) in &nodes {
        if n.role() == Role::TextInput || format!("{:?}", n.role()).contains("Text") {
            println!("textish node: role={:?} label={:?}", n.role(), n.label());
        }
    }
    // focus via click on input area then type
    let inp = nodes
        .iter()
        .find(|(_, n)| format!("{:?}", n.role()).contains("TextInput") || n.label().map(|l| l.contains("Type here")).unwrap_or(false))
        .and_then(|(_, n)| n.bounds());
    if let Some(b) = inp {
        click(&mut ctx, &mut off, &mut app, (((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32));
    }
    ctx.input.text.push_str("hello 世界");
    ctx.frame(&mut off, &mut app);
    // preedit (IME composition) simulation
    ctx.input.preedit = "へんかんちゅう".to_string();
    ctx.input.preedit_cursor = Some((0, "へんかんちゅう".len()));
    ctx.frame(&mut off, &mut app);
    println!("ime flag on last frame output check done");
    dump_tree(&ctx, "after-type+preedit");
    snapshot_ppm(&off, &format!("{out}/frame3.ppm"));

    // key event: Enter submits?
    ctx.input.keys.push(Key::Enter);
    let out1 = ctx.frame(&mut off, &mut app);
    println!("enter frame: drawn={} ime={} ime_area={:?}", out1.drawn, out1.ime, out1.ime_area);
    dump_tree(&ctx, "after-enter");
    snapshot_ppm(&off, &format!("{out}/frame4.ppm"));

    // perf: N frames of full repaint
    let t0 = Instant::now();
    let n = 200;
    let mut drawn = 0;
    for _ in 0..n {
        ctx.input.text.push_str("x");
        if ctx.frame(&mut off, &mut app).drawn {
            drawn += 1;
        }
    }
    let el = t0.elapsed();
    println!(
        "perf: {} frames in {:?} -> {:.2} ms/frame avg (drawn {}/{}), snapshot {}x{}",
        n,
        el,
        el.as_secs_f64() * 1000.0 / n as f64,
        drawn,
        n,
        off.snapshot().width,
        off.snapshot().height
    );
    Ok(())
}
