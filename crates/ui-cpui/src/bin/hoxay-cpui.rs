//! `hoxay-cpui` — CPUI product host entry point (issue #1003, parent
//! #940). Opens the native hoxay shell window; bridge/store/surface
//! wiring lands in #1004–#1006.
//!
//!   cargo run -p ui-cpui --bin hoxay-cpui

use ui_cpui::instance_lock::{self, InstanceState};
use ui_cpui::product_app::ProductApp;
use ui_cpui::startup;
use ui_cpui::story_app::cpui_theme;

/// Take the single-instance lock for the herdr session this process
/// will attach to (issue #1085) — the same contract the GPUI
/// (`crates/herdr-ui/src/core/instance_lock.rs`) and Electron
/// (`shared/sessionLock.ts`) hosts hold, keyed by the herdr socket
/// path so every backend and profile guards the same session. The
/// lock is best-effort: it never touches the owning process or the
/// herdr server (ADR-0039), and a stale lock is reclaimed by the
/// liveness check on the next launch.
fn instance_guard() -> Option<(InstanceState, std::path::PathBuf, String)> {
    let session = herdr_bridge::herdr_socket_path();
    // The lock roots at the socket's directory, not this app's state
    // dir, so the Electron and native hosts guard the same session
    // against each other (issue #1085).
    let state_dir = instance_lock::session_lock_root(&session)?;
    let state = instance_lock::acquire(&state_dir, &session);
    Some((state, state_dir, session))
}

/// The standard macOS menubar, mirroring what Electron's
/// `autoHideMenuBar` leaves in place (issue #1014). `Command` items
/// route back into the app: chord items re-enter the input pipeline as
/// shortcuts so the existing copy/paste/select-all handling applies,
/// and window items use the same output flags as the caption buttons.
/// Only installed on macOS; other platforms have no global menubar.
#[cfg(target_os = "macos")]
fn app_menus() -> Vec<cpui::MenuSpec> {
    use cpui::{Key, KeyCode, MenuCommand, MenuEntry, MenuSpec, Mods, NativeMenuAction, Shortcut};

    let cmd = Mods {
        cmd: true,
        ..Mods::default()
    };
    let chord = |key: char, mods: Mods| {
        MenuCommand::Shortcut(Shortcut {
            key: KeyCode::Char(key),
            mods,
        })
    };
    let command = |title: &str, key: Option<Shortcut>, command: MenuCommand| MenuEntry::Command {
        title: title.to_string(),
        key,
        command,
    };
    let sc = |key: char, mods: Mods| {
        Some(Shortcut {
            key: KeyCode::Char(key),
            mods,
        })
    };

    vec![
        // The first menu's title is replaced by the app name.
        MenuSpec::new(
            "hoxay",
            vec![
                MenuEntry::Native {
                    title: "About hoxay".into(),
                    key: None,
                    action: NativeMenuAction::About,
                },
                MenuEntry::Separator,
                MenuEntry::Native {
                    title: "Services".into(),
                    key: None,
                    action: NativeMenuAction::Services,
                },
                MenuEntry::Separator,
                MenuEntry::Native {
                    title: "Hide hoxay".into(),
                    key: sc('h', cmd),
                    action: NativeMenuAction::Hide,
                },
                MenuEntry::Native {
                    title: "Hide Others".into(),
                    key: sc('h', Mods { alt: true, ..cmd }),
                    action: NativeMenuAction::HideOthers,
                },
                MenuEntry::Native {
                    title: "Show All".into(),
                    key: None,
                    action: NativeMenuAction::ShowAll,
                },
                MenuEntry::Separator,
                command("Quit hoxay", sc('q', cmd), MenuCommand::Quit),
            ],
        ),
        MenuSpec::new(
            "File",
            vec![MenuEntry::Native {
                title: "Close Window".into(),
                // Command-W is owned by the pane.close binding.
                key: None,
                action: NativeMenuAction::CloseWindow,
            }],
        ),
        MenuSpec::new(
            "Edit",
            vec![
                command("Undo", sc('z', cmd), chord('z', cmd)),
                command(
                    "Redo",
                    sc('z', Mods { shift: true, ..cmd }),
                    chord('z', Mods { shift: true, ..cmd }),
                ),
                MenuEntry::Separator,
                command("Cut", sc('x', cmd), chord('x', cmd)),
                command("Copy", sc('c', cmd), chord('c', cmd)),
                command("Paste", sc('v', cmd), chord('v', cmd)),
                command(
                    "Paste and Match Style",
                    sc('v', Mods { alt: true, shift: true, ..cmd }),
                    chord('v', Mods { alt: true, shift: true, ..cmd }),
                ),
                command(
                    "Delete",
                    None,
                    MenuCommand::Shortcut(Shortcut {
                        key: KeyCode::Named(Key::Delete),
                        mods: Mods::default(),
                    }),
                ),
                MenuEntry::Separator,
                command("Select All", sc('a', cmd), chord('a', cmd)),
            ],
        ),
        MenuSpec::new(
            "View",
            vec![command(
                "Toggle Full Screen",
                sc('f', Mods { ctrl: true, ..cmd }),
                MenuCommand::Fullscreen,
            )],
        ),
        MenuSpec::window_menu(
            "Window",
            vec![
                command("Minimize", sc('m', cmd), MenuCommand::Minimize),
                command("Zoom", None, MenuCommand::Zoom),
                MenuEntry::Separator,
                MenuEntry::Native {
                    title: "Bring All to Front".into(),
                    key: None,
                    action: NativeMenuAction::ArrangeInFront,
                },
            ],
        ),
    ]
}

#[cfg(not(target_os = "macos"))]
fn app_menus() -> Vec<cpui::MenuSpec> {
    Vec::new()
}

fn main() -> Result<(), cpui::Error> {
    let cli_args: Vec<String> = std::env::args().skip(1).collect();
    if cli_args.iter().any(|arg| arg == "--font-licenses") {
        println!(
            "{}\n{}",
            include_str!("../theme/fonts/Inter-LICENSE.txt"),
            include_str!("../theme/fonts/JetBrainsMono-LICENSE.txt"),
        );
        return Ok(());
    }

    // Issue #609 parity: anchor the startup clock at the earliest Rust
    // point, then mark each phase so spawn→operable stays measurable on
    // the CPUI shell like it is on Electron/GPUI.
    startup::init();
    startup::mark("app.init");

    // Issue #1182: this binary IS the CPUI product host — declare it so
    // identity consumers (startup log, --diagnose, forensics dump) report
    // the execution-path truth even though the packaged exe is named
    // `hoxay` for every flavor.
    ui_cpui::identity::set_host(ui_cpui::identity::PRODUCT_HOST);

    // Issue #1182: read-only runtime identity. `--version`/`--diagnose`
    // print the canonical identity JSON and exit before the instance
    // guard, window or bridge — no session is touched, nothing is
    // written but stdout.
    if cli_args
        .iter()
        .any(|a| a == "--version" || a == "-V" || a == "--diagnose")
    {
        println!("{}", ui_cpui::identity::current());
        return Ok(());
    }

    // Same identity into the bounded startup log so post-hoc diagnosis
    // (and the forensics dump's `app` block) carries host/build/provider
    // without guessing from file names or install flavor.
    let identity = ui_cpui::identity::current();
    if let serde_json::Value::Object(fields) = identity {
        let mut record = serde_json::Map::new();
        record.insert("stage".into(), serde_json::json!("app.identity"));
        for (k, v) in fields {
            record.insert(k, v);
        }
        startup::log_record(&serde_json::Value::Object(record).to_string());
    }

    // Issue #1085: one product instance per herdr session. Two hoxay
    // processes against one session fight over the operator role and
    // the pane focus, and one of the windows silently stops
    // responding. The guard refuses the second instance; it never
    // touches the owning process or the herdr server (ADR-0039).
    let guard = instance_guard();
    if let Some((InstanceState::AlreadyRunning(pid), _, _)) = guard {
        eprintln!(
            "hoxay-cpui: another hoxay instance (pid {pid}) already owns this herdr \
             session; not starting a second one"
        );
        std::process::exit(2);
    }

    // Window metrics mirror the shipping Electron contract
    // (`desktop/main.ts`: 1440x900, min 960x600) rather than the GPUI
    // host's dev defaults. `HOXAY_CPUI_WINDOW_SIZE=WxH` overrides both
    // for capture scenarios (e.g. the narrow-sheet proof leg) and drops
    // the contract floor so sub-960 widths stay reachable; unset keeps
    // the contract size and minimum.
    let size_env = std::env::var("HOXAY_CPUI_WINDOW_SIZE").ok();
    let (win_w, win_h) = size_env
        .as_deref()
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?))
        })
        .unwrap_or((1440.0, 900.0));
    let (min_w, min_h) = if size_env.is_some() {
        (480.0_f32, 320.0_f32)
    } else {
        (960.0_f32, 600.0_f32)
    };
    let fonts = ui_cpui::tokens::product_fonts();
    let options = cpui::Options::new("hoxay")
        .size(win_w, win_h)
        .min_size(min_w.min(win_w), min_h.min(win_h))
        .themes(cpui_theme(false), cpui_theme(true))
        .fonts(fonts.clone());

    // ADR-0042 / #1018: macOS `titleBarStyle: "hiddenInset"` — the
    // transparent titlebar with the traffic lights at the Electron
    // position inside the 52px topbar.
    #[cfg(target_os = "macos")]
    let options = options.title_bar(cpui::TitleBarStyle::HiddenInset {
        traffic_light_position: Some((16.0, 19.0)),
    });

    // ADR-0042 Windows leg: `titleBarStyle: "hidden"` +
    // `titleBarOverlay`. cpui strips `WS_CAPTION` (keeping
    // `WS_THICKFRAME`, so resize borders and snap layouts survive) and
    // extends the DWM glass frame; drag comes from the shell's
    // `.window_drag()` header strips and min/max/close are app-drawn
    // caption buttons (`shell::caption_buttons`) calling
    // `Ui::minimize_window`/`toggle_maximized`/`request_close_window`.
    // `height` matches the 52px topbar the shell already reserves.
    // `None` colors make the DWM caption attributes follow the live
    // theme's surface/foreground on every apply and `ThemeChanged`
    // sync — the Electron `titleBarOverlay` colors are the theme's own
    // tokens here, so an appearance flip re-tints them for free.
    #[cfg(windows)]
    let options = options.title_bar(cpui::TitleBarStyle::HiddenOverlay {
        height: ui_cpui::window_state::PRODUCT_TOPBAR_HEIGHT,
        color: None,
        symbol_color: None,
    });

    // Issue #1014 (2026-12-12 real-use report): the macOS menubar must
    // carry the standard App/Edit/View/Window menus. winit's built-in
    // menu only has the app menu, so the Window menu was empty and
    // Toggle Full Screen / Minimize / Zoom had no command path.
    // `autoHideMenuBar` on the Electron leg means the standard macOS
    // menu set *is* the contract — no app-specific items.
    let options = options.menus(app_menus());

    // cpui::run owns event-loop + window creation; the mark lands
    // immediately before it so `window.open→view.firstFrame` stays a
    // meaningful delta.
    startup::mark("window.open");
    let result = cpui::run(options, ProductApp::with_fonts(fonts));
    // Release the session lock (issue #1085) so the next launch is not
    // held back by this instance's lock. A lock whose owner died is
    // reclaimed by the liveness check anyway, so this is a courtesy, not
    // a correctness requirement.
    if let Some((InstanceState::Acquired, dir, session)) = guard {
        instance_lock::release(&dir, &session);
    }
    result
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use cpui::{MenuCommand, MenuEntry, NativeMenuAction};

    #[test]
    fn file_menu_closes_the_window_without_claiming_the_pane_shortcut() {
        let menus = app_menus();
        let file = menus
            .iter()
            .find(|menu| menu.title == "File")
            .expect("Pen File menu");
        assert!(matches!(
            file.items.as_slice(),
            [MenuEntry::Native { title, key: None, action: NativeMenuAction::CloseWindow }]
                if title == "Close Window"
        ));
        assert!(keybinds::matches_action(
            "pane.close",
            "w",
            keybinds::KeyMods {
                meta: true,
                ..Default::default()
            },
            "global",
            "ui-cpui",
        ));
    }

    #[test]
    fn view_menu_labels_fullscreen_for_both_directions() {
        let menus = app_menus();
        let view = menus.iter().find(|menu| menu.title == "View").unwrap();
        assert!(view.items.iter().any(|entry| matches!(
            entry,
            MenuEntry::Command { title, key: Some(key), command: MenuCommand::Fullscreen }
                if title == "Toggle Full Screen"
                    && key.key == cpui::KeyCode::Char('f')
                    && key.mods == (cpui::Mods { cmd: true, ctrl: true, ..Default::default() })
        )));
    }
}
