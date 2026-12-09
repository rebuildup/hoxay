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

fn main() -> Result<(), cpui::Error> {
    // Issue #609 parity: anchor the startup clock at the earliest Rust
    // point, then mark each phase so spawn→operable stays measurable on
    // the CPUI shell like it is on Electron/GPUI.
    startup::init();
    startup::mark("app.init");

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
    let options = cpui::Options::new("hoxay")
        .size(win_w, win_h)
        .min_size(min_w.min(win_w), min_h.min(win_h))
        .themes(cpui_theme(false), cpui_theme(true));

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
    // `Ui::minimize_window`/`toggle_maximized`/`close_window`.
    // `height` matches the 52px topbar the shell already reserves.
    // `None` colors make the DWM caption attributes follow the live
    // theme's surface/foreground on every apply and `ThemeChanged`
    // sync — the Electron `titleBarOverlay` colors are the theme's own
    // tokens here, so an appearance flip re-tints them for free.
    #[cfg(windows)]
    let options = options.title_bar(cpui::TitleBarStyle::HiddenOverlay {
        height: ui_cpui::window_state::TOPBAR_HEIGHT,
        color: None,
        symbol_color: None,
    });

    // cpui::run owns event-loop + window creation; the mark lands
    // immediately before it so `window.open→view.firstFrame` stays a
    // meaningful delta.
    startup::mark("window.open");
    let result = cpui::run(options, ProductApp::new());
    // Release the session lock (issue #1085) so the next launch is not
    // held back by this instance's lock. A lock whose owner died is
    // reclaimed by the liveness check anyway, so this is a courtesy, not
    // a correctness requirement.
    if let Some((InstanceState::Acquired, dir, session)) = guard {
        instance_lock::release(&dir, &session);
    }
    result
}
