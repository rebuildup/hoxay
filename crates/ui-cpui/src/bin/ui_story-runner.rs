//! CPUI Native Story Runner (issue #913, program #908).
//!
//! Executes `herdr-t3/story-manifest` v1 stories headlessly: for every
//! story × case × theme it mounts the case on `Offscreen` + `Context`,
//! captures a PNG snapshot and the AccessKit semantic tree, delivers
//! declared actions via injected `Input`, evaluates `expect`/`then`
//! blocks with the same logic as the Web runner, and writes
//! `herdr-t3/story-evidence` v1 JSON.
//!
//!   cargo run -p ui-cpui --bin ui-story-runner -- \
//!     [--stories-dir DIR] [--story ui.button] [--out DIR] \
//!     [--inject-fault drop-first-role-node]
//!
//! Defaults: stories at `<workspace>/quality/harness/story/stories`,
//! evidence at `<workspace>/quality/harness/story/evidence/cpui`.

use std::path::{Path, PathBuf};

use cpui::accesskit::Node as AccessNode;
use cpui::{Context, Key, Offscreen};
use ui_cpui::manifest::{Action, Case, Manifest, RoleExpect};
use ui_cpui::observe::{self, Observed};
use ui_cpui::story_app::{cpui_theme, StoryApp};

struct Args {
    stories_dir: PathBuf,
    out_dir: PathBuf,
    only_story: Option<String>,
    inject_fault: Option<String>,
}

fn parse_args() -> Args {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let get = |name: &str| -> Option<String> {
        argv.iter()
            .position(|a| a == name)
            .and_then(|i| argv.get(i + 1))
            .cloned()
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf();
    Args {
        stories_dir: get("--stories-dir")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("quality/harness/story/stories")),
        out_dir: get("--out")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("quality/harness/story/evidence/cpui")),
        only_story: get("--story"),
        inject_fault: get("--inject-fault"),
    }
}

fn story_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read stories dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            story_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "json") {
            out.push(path);
        }
    }
}

fn load_manifests(dir: &Path, only: &Option<String>) -> Vec<Manifest> {
    let mut files = Vec::new();
    story_files(dir, &mut files);
    files.sort();
    files
        .iter()
        .filter_map(|f| {
            let text = std::fs::read_to_string(f).expect("read manifest");
            let m: Manifest = serde_json::from_str(&text).expect("parse manifest");
            if only.as_ref().is_none_or(|o| *o == m.id) {
                Some(m)
            } else {
                None
            }
        })
        .collect()
}

fn key_named(name: &str) -> Option<Key> {
    use Key as K;
    Some(match name.to_ascii_lowercase().as_str() {
        "enter" | "return" => K::Enter,
        "escape" | "esc" => K::Escape,
        "tab" => K::Tab,
        "space" | " " => K::Space,
        "backspace" => K::Backspace,
        "delete" => K::Delete,
        "left" => K::Left,
        "right" => K::Right,
        "up" => K::Up,
        "down" => K::Down,
        "home" => K::Home,
        "end" => K::End,
        "pageup" => K::PageUp,
        "pagedown" => K::PageDown,
        _ => return None,
    })
}

/// Deliver one manifest action through `ctx.input`, mirroring the Web
/// runner's `act()` semantics. Returns (delivered, matched_count).
fn act(
    ctx: &mut Context,
    off: &mut Offscreen,
    app: &mut StoryApp,
    action: &Action,
    obs: &Observed,
) -> (bool, usize) {
    let target = action.target.as_ref();
    let hits: Vec<&ui_cpui::observe::ObservedNode> = match target {
        Some(t) => obs.nodes.iter().filter(|n| observe_match(n, t)).collect(),
        None => Vec::new(),
    };
    let center = hits
        .first()
        .map(|n| (n.bounds.x + n.bounds.w / 2.0, n.bounds.y + n.bounds.h / 2.0));

    match action.action.as_str() {
        "click" => {
            let Some((x, y)) = center else {
                return (false, 0);
            };
            ctx.input.pointer = Some((x, y));
            ctx.input.pressed = true;
            ctx.input.down = true;
            ctx.frame(off, app);
            ctx.input.released = true;
            ctx.input.down = false;
            ctx.frame(off, app);
            (true, hits.len())
        }
        "hover" => {
            let Some((x, y)) = center else {
                return (false, 0);
            };
            ctx.input.pointer = Some((x, y));
            ctx.input.down = false;
            ctx.frame(off, app);
            (true, hits.len())
        }
        "type" => {
            let text = action
                .params
                .as_ref()
                .and_then(|p| p.get("text"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if let Some((x, y)) = center {
                ctx.input.pointer = Some((x, y));
                ctx.input.pressed = true;
                ctx.input.down = true;
                ctx.frame(off, app);
                ctx.input.released = true;
                ctx.input.down = false;
                ctx.frame(off, app);
            }
            ctx.input.text.push_str(&text);
            ctx.frame(off, app);
            (true, hits.len().max(if center.is_some() { 1 } else { 0 }))
        }
        "key" => {
            let name = action
                .params
                .as_ref()
                .and_then(|p| p.get("key"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let Some(key) = key_named(name) else {
                return (false, 0);
            };
            ctx.input.keys.push(key);
            ctx.frame(off, app);
            (true, hits.len())
        }
        "scroll" => {
            let delta = action
                .params
                .as_ref()
                .and_then(|p| p.get("delta").or_else(|| p.get("rows")))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as f32;
            ctx.input.scroll = delta;
            ctx.frame(off, app);
            (true, hits.len())
        }
        _ => (false, 0),
    }
}

fn observe_match(n: &ui_cpui::observe::ObservedNode, m: &RoleExpect) -> bool {
    observe::match_node(n, m)
}

fn write_png(path: &Path, pixels: &[u32], width: u32, height: u32) {
    let mut data = Vec::with_capacity(pixels.len() * 4);
    for px in pixels {
        // Snapshot is 0xAARRGGBB; composite onto the page background is
        // already done by the renderer — emit RGBA as stored.
        let a = (*px >> 24) as u8;
        let r = (*px >> 16) as u8;
        let g = (*px >> 8) as u8;
        let b = *px as u8;
        data.extend_from_slice(&[r, g, b, a]);
    }
    let file = std::fs::File::create(path).expect("create png");
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    writer.write_image_data(&data).expect("png data");
}

fn git_sha() -> String {
    std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".into())
}

fn run_case(
    manifest: &Manifest,
    kase: &Case,
    theme: &str,
    args: &Args,
    sha: &str,
) -> (String, &'static str) {
    let dark = theme != "light";
    let vp = manifest.viewport.clone().unwrap_or_default();
    let tag = format!("{}__{}__{}", manifest.id, kase.id, theme);

    let drop = if args.inject_fault.as_deref() == Some("drop-first-role-node") {
        kase.expect
            .as_ref()
            .and_then(|e| e.role.as_ref())
            .and_then(|r| r.first())
            .cloned()
    } else {
        None
    };
    let mut app = StoryApp::new(kase.root.clone(), dark, drop, vp.width - 48.0);
    match args.inject_fault.as_deref() {
        Some("drop-first-asset") => app.cx.drop_asset = true,
        Some("inflate-first-node") => app.cx.inflate = true,
        _ => {}
    }
    let drop_action = args.inject_fault.as_deref() == Some("drop-first-action");
    let theme_obj = cpui_theme(dark);
    let mut ctx = Context::new(theme_obj);
    // Web resolves `font-mono`'s `ui-monospace` to Menlo on macOS
    // Chromium; the platform default puts SF NS Mono first, which
    // rasterizes every mono run differently. Prepend Menlo so the
    // story leg matches the Web leg's resolved family.
    let mut fonts = cpui::FontSet::default();
    fonts.mono = vec![cpui::FontSpec::Name("Menlo".into())];
    let mut off = Offscreen::with_fonts(vp.width, vp.height, vp.scale, &fonts).expect("offscreen");

    // Perf axis (issue #936): steady-state frame cost. Two warmup frames
    // absorb first-paint/shader costs, then the median of 7 timed
    // ctx.frame calls.
    for _ in 0..2 {
        ctx.frame(&mut off, &mut app);
    }
    let mut frame_times: Vec<f64> = Vec::new();
    // STORY_FRAME_ITERS overrides the median-of-7 loop for profiling;
    // the recorded metric stays the median of all samples either way.
    let frame_iters: usize = std::env::var("STORY_FRAME_ITERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(7);
    for _ in 0..frame_iters {
        let frame_t0 = std::time::Instant::now();
        let out = ctx.frame(&mut off, &mut app);
        if std::env::var("DEBUG_PERF").is_ok() {
            eprintln!(
                "frame {}ms drawn={} damaged={:.0}",
                frame_t0.elapsed().as_secs_f64() * 1000.0,
                out.drawn,
                out.damaged
            );
        }
        frame_times.push(frame_t0.elapsed().as_secs_f64() * 1000.0);
    }
    frame_times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let frame_ms = frame_times[frame_times.len() / 2];
    if std::env::var("DEBUG_NODES").is_ok() {
        eprintln!("component instances: {}", app.cx.node_counter);
    }
    let nodes: Vec<(cpui::accesskit::NodeId, AccessNode)> = ctx.accessibility().nodes.clone();
    let obs = observe::observe(&nodes);
    if std::env::var("DEBUG_NODES").is_ok() {
        for n in &obs.nodes {
            eprintln!(
                "node role={} label={:?} bounds={:?}",
                n.role, n.label, n.bounds
            );
        }
    }

    let png = args.out_dir.join(format!("{tag}.png"));
    {
        let snap = off.snapshot();
        write_png(&png, &snap.pixels, snap.width, snap.height);
    }

    let expect_result = kase
        .expect
        .as_ref()
        .map(|e| observe::evaluate(e, &obs))
        .unwrap_or_else(|| serde_json::json!({}));
    let mut v = observe::verdict(&expect_result);

    let mut action_results = Vec::new();
    for action in kase.actions.iter().flatten() {
        let (delivered, matched) = if drop_action {
            (false, 0)
        } else {
            act(&mut ctx, &mut off, &mut app, action, &obs)
        };
        let mut then_result = None;
        let mut then_shot = String::new();
        if let Some(then) = &action.r#then {
            let nodes: Vec<(cpui::accesskit::NodeId, AccessNode)> =
                ctx.accessibility().nodes.clone();
            let obs2 = observe::observe(&nodes);
            let r = observe::evaluate(then, &obs2);
            if observe::verdict(&r) == "FAIL" {
                v = "FAIL";
            }
            then_shot = format!("{tag}__post-{}.png", action_results.len());
            let snap = off.snapshot();
            write_png(
                &args.out_dir.join(&then_shot),
                &snap.pixels,
                snap.width,
                snap.height,
            );
            then_result = Some(r);
        }
        if !delivered {
            v = "FAIL";
        }
        action_results.push(serde_json::json!({
            "action": action.action,
            "target": action.target.clone(),
            "delivered": delivered,
            "matched": matched,
            "then": then_result,
            "then_ok": action.r#then.as_ref().map(|_| observe::verdict(
                then_result.as_ref().unwrap_or(&serde_json::json!({})))),
            "capture": if then_shot.is_empty() { serde_json::Value::Null } else { then_shot.into() },
        }));
    }

    let record = serde_json::json!({
        "format": "herdr-t3/story-evidence",
        "version": 1,
        "adapter": "cpui",
        "cpui_version": env!("CARGO_PKG_VERSION"),
        "story": manifest.id.clone(),
        "level": manifest.level.clone(),
        "case": kase.id,
        "theme": theme,
        "viewport": vp,
        "git_sha": sha,
        "inject_fault": args.inject_fault,
        "verdict": v,
        "expect": expect_result,
        "actions": action_results,
        "observed": {
            "text": obs.text,
            "text_chars": obs.text.len(),
            "node_count": obs.nodes.len(),
            "nodes": obs.nodes,
        },
        "tokens": ui_cpui::tokens::tokens_json(dark),
        "assets": {
            "icon": app.cx.assets_icon,
            "svg": app.cx.assets_svg,
            "img": app.cx.assets_img,
        },
        "perf": { "frame_ms": frame_ms, "method": "ctx.frame-median-of-7" },
        "captures": { "initial": format!("{tag}.png") },
    });
    std::fs::write(
        args.out_dir.join(format!("{tag}.json")),
        serde_json::to_string_pretty(&record).unwrap() + "\n",
    )
    .expect("write evidence");
    (tag, v)
}

fn main() {
    let args = parse_args();
    std::fs::create_dir_all(&args.out_dir).expect("create out dir");
    let manifests = load_manifests(&args.stories_dir, &args.only_story);
    if manifests.is_empty() {
        eprintln!("no stories matched");
        std::process::exit(1);
    }
    let sha = git_sha();
    let mut pass = 0usize;
    let mut fail = 0usize;
    for m in &manifests {
        let themes = m
            .theme
            .clone()
            .unwrap_or_else(|| vec!["dark".into(), "light".into()]);
        for kase in &m.cases {
            for theme in &themes {
                let (tag, v) = run_case(m, kase, theme, &args, &sha);
                println!("{v} {tag}");
                if v == "PASS" {
                    pass += 1;
                } else {
                    fail += 1;
                }
            }
        }
    }
    println!("\n{pass} PASS, {fail} FAIL -> {}", args.out_dir.display());
    if fail > 0 {
        std::process::exit(1);
    }
}
