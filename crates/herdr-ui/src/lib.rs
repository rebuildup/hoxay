//! herdr-ui — the product-intended GPUI host for herdr-t3 (issue #618,
//! migration program #233, boundary B6 / roadmap boundary 5).
//!
//! This is NOT the conformance test host (`ui-test-host`): it is the
//! scaffold of the shipping GPUI application — `gpui::Application` +
//! main window, the T3 app-shell layout (sidebar / tabstrip / pane
//! grid) rendered from `state-projections` view models and `ui-kit`
//! tokens/primitives (`design-system@1`), and session wiring through
//! `herdr-bridge` `ClientSession`/`SessionHub`.
//!
//! Honesty boundary (capability negotiation, contract C5.8): the UI
//! only renders what the bridge actually delivers. Terminal panes are
//! placeholders — the real terminal surface is issue #620 — and
//! capabilities a backend does not advertise (`ready.capabilities`)
//! are surfaced as unavailable rather than faked.
//!
//! ## Platform status
//!
//! - macOS: `gpui::Application` window with `appears_transparent`
//!   titlebar + traffic-light inset per `docs/design/ux/app-shell.md` §1.3
//!   (hiddenInset equivalent). Verified by build; visual/OS evidence
//!   is collected at RC freeze (`os-real-device` gate).
//! - Windows 11: gpui 0.2.2 ships a Windows platform
//!   (`gpui_windows`: Win32/D3D11), and `herdr-bridge` already maps
//!   `herdr.sock` to the named pipe. Gaps: no Windows titlebar-overlay
//!   (`titleBarOverlay` WCO) integration yet, no Windows-specific
//!   verification on this ticket — both are B7/OS-evidence work.
//! - Linux: not a target (AGENTS.md §1); gpui would run headless/X11
//!   but nothing here is validated for it.

#[path = "icons/agent_identity.rs"]
pub mod agent_identity;
#[path = "views/app_view.rs"]
pub mod app_view;
#[path = "plugins/activity/artifacts.rs"]
pub mod artifacts;
#[path = "plugins/activity/automations.rs"]
pub mod automations;
#[path = "core/bridge_host.rs"]
pub mod bridge_host;
#[path = "views/cards.rs"]
pub mod cards;
#[path = "plugins/activity/checkpoints.rs"]
pub mod checkpoints;
#[path = "context/card.rs"]
pub mod context_card;
#[path = "context/menu.rs"]
pub mod context_menu;
#[path = "plugins/agent/controls.rs"]
pub mod controls;
#[path = "plugins/agent/conversations.rs"]
pub mod conversations;
#[path = "views/dialogs.rs"]
pub mod dialogs;
#[path = "debug/drag.rs"]
pub mod drag;
#[path = "debug/forensics.rs"]
pub mod forensics;
#[path = "chrome/ghostty_theme.rs"]
pub mod ghostty_theme;
#[path = "plugins/code/git.rs"]
pub mod git;
#[path = "plugins/agent/handoffs.rs"]
pub mod handoffs;
#[path = "icons/registry.rs"]
pub mod icons;
#[path = "plugins/agent/inbox.rs"]
pub mod inbox;
#[path = "plugins/platform/machines.rs"]
pub mod machines;
#[path = "plugins/platform/mcp.rs"]
pub mod mcp;
#[path = "core/model.rs"]
pub mod model;
#[path = "chrome/motion.rs"]
pub mod motion;
// notices/attention live in state-projections (shared with ui-cpui);
// re-exported so `crate::notices::` paths keep working.
pub use state_projections::notices;
#[path = "chrome/help.rs"]
pub mod help;
#[path = "chrome/palette.rs"]
pub mod palette;
#[path = "views/pane_terminal.rs"]
pub mod pane_terminal;
#[path = "perf/driver.rs"]
pub mod perf_driver;
#[path = "perf/report.rs"]
pub mod perf_report;
#[path = "core/persist.rs"]
pub mod persist;
#[path = "core/instance_lock.rs"]
pub mod instance_lock;
#[path = "core/plugins.rs"]
pub mod plugins;
#[path = "plugins/code/project_scripts.rs"]
pub mod project_scripts;
#[path = "plugins/code/projects.rs"]
pub mod projects;
// Structured copy candidates (issue #429) — shared with the CPUI
// shell; `crate::report_copy::` paths keep working through the
// re-export, same pattern as `notices` above.
pub use state_projections::report_copy;
#[path = "views/right_panel.rs"]
pub mod right_panel;
#[path = "plugins/platform/secrets.rs"]
pub mod secrets;
#[path = "chrome/settings.rs"]
pub mod settings;
#[path = "chrome/shortcuts.rs"]
pub mod shortcuts;
#[path = "chrome/startup.rs"]
pub mod startup;
#[path = "plugins/platform/textgen.rs"]
pub mod textgen;
#[path = "views/text_field.rs"]
pub mod text_field;
#[path = "core/ui_rpc.rs"]
pub mod ui_rpc;
#[path = "plugins/platform/usage.rs"]
pub mod usage;
#[path = "plugins/code/worktrees.rs"]
pub mod worktrees;

use gpui::{
    point, px, App, AppContext, Bounds, Pixels, SharedString, TitlebarOptions, WindowBounds,
    WindowOptions,
};

/// Window bounds for the main window. `HERDR_UI_WINDOW_SIZE` (`WxH`)
/// and `HERDR_UI_WINDOW_POSITION` (`X,Y`) override the default
/// 1280x800@(80,80) so capture/evidence runs can match the Electron
/// harness's 1440x900 logical viewport (issue #802). Invalid values
/// fall back to the default — measurement tooling must never wedge
/// the product window.
fn window_bounds() -> Bounds<Pixels> {
    let (w, h) = std::env::var("HERDR_UI_WINDOW_SIZE")
        .ok()
        .and_then(|v| {
            let (w, h) = v.split_once(['x', 'X'])?;
            Some((w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?))
        })
        .filter(|(w, h)| *w > 0.0 && *h > 0.0)
        .unwrap_or((1280.0, 800.0));
    let (x, y) = std::env::var("HERDR_UI_WINDOW_POSITION")
        .ok()
        .and_then(|v| {
            let (x, y) = v.split_once(',')?;
            Some((x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?))
        })
        .unwrap_or((80.0, 80.0));
    Bounds::new(point(px(x), px(y)), gpui::size(px(w), px(h)))
}

/// Window chrome per `docs/design/ux/app-shell.md` §1.3: the T3 desktop
/// uses `titleBarStyle: "hiddenInset"` on macOS with traffic lights at
/// `x:16, y: topbar/2 - radius`. GPUI's `appears_transparent` +
/// `traffic_light_position` is the equivalent mechanism; the 52px
/// topbar the lights vertically center in is rendered by the shell.
#[cfg(target_os = "macos")]
fn window_options() -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(window_bounds())),
        titlebar: Some(TitlebarOptions {
            title: Some(SharedString::from("hoxay")),
            appears_transparent: true,
            // 52px topbar, ~7px traffic-light radius -> y ≈ 19.
            traffic_light_position: Some(point(px(16.0), px(19.0))),
        }),
        focus: true,
        show: true,
        kind: gpui::WindowKind::Normal,
        is_movable: true,
        is_resizable: true,
        is_minimizable: true,
        display_id: None,
        window_background: gpui::WindowBackgroundAppearance::Opaque,
        app_id: None,
        window_min_size: Some(gpui::size(px(640.0), px(480.0))),
        window_decorations: None,
        tabbing_identifier: None,
    }
}

/// Windows: same logical window; `appears_transparent` maps to the
/// hidden-titlebar path in gpui_windows. The T3 `titleBarOverlay`
/// (WCO) caption-strip reservation is NOT implemented — controls may
/// collide with min/max/close until B7 lands it. Documented gap.
#[cfg(target_os = "windows")]
fn window_options() -> WindowOptions {
    let mut options = window_options_shared();
    // Windows keeps the standard frame for now; flipping to a fully
    // custom caption strip is B7 work (see module docs).
    options.titlebar = Some(TitlebarOptions {
        title: Some(SharedString::from("hoxay")),
        appears_transparent: false,
        traffic_light_position: None,
    });
    options
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn window_options() -> WindowOptions {
    // Linux/other: unsupported target; keep a plain windowed default so
    // the crate still compiles for `cargo check`/docs on those hosts.
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(window_bounds())),
        titlebar: Some(TitlebarOptions {
            title: Some(SharedString::from("hoxay")),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        focus: true,
        show: true,
        kind: gpui::WindowKind::Normal,
        is_movable: true,
        is_resizable: true,
        is_minimizable: true,
        display_id: None,
        window_background: gpui::WindowBackgroundAppearance::Opaque,
        app_id: None,
        window_min_size: Some(gpui::size(px(640.0), px(480.0))),
        window_decorations: None,
        tabbing_identifier: None,
    }
}

/// Shared WindowOptions body used by the Windows cfg (kept separate so
/// the macOS literal stays the single source of truth for fields both
/// platforms agree on).
#[cfg(target_os = "windows")]
fn window_options_shared() -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(window_bounds())),
        titlebar: None,
        focus: true,
        show: true,
        kind: gpui::WindowKind::Normal,
        is_movable: true,
        is_resizable: true,
        is_minimizable: true,
        display_id: None,
        window_background: gpui::WindowBackgroundAppearance::Opaque,
        app_id: None,
        window_min_size: Some(gpui::size(px(640.0), px(480.0))),
        window_decorations: None,
        tabbing_identifier: None,
    }
}

/// Take the single-instance lock for the herdr session this process will
/// attach to (issue #1085).
///
/// The session is identified by the herdr socket path, which is exactly
/// what distinguishes one session from another — `HERDR_SOCKET` when
/// set, else the platform default. The lock lives beside the product's
/// own state so it follows the profile.
///
/// The lock is released explicitly when the app returns. It does not
/// have to be: a lock whose owner died is reclaimed by the liveness
/// check on the next launch, so an unclean exit costs nothing but a
/// pid-liveness probe.
fn instance_guard() -> Option<(instance_lock::InstanceState, std::path::PathBuf, String)> {
    let session = herdr_bridge::herdr_socket_path();
    // The lock roots at the socket's directory, not this app's state
    // dir, so the Electron and native hosts guard the same session
    // against each other (issue #1085).
    let state_dir = instance_lock::session_lock_root(&session)?;
    let state = instance_lock::acquire(&state_dir, &session);
    Some((state, state_dir, session))
}

/// Application entry: GPUI app + one main window hosting [`app_view::AppView`].
pub fn run() {
    // Issue #609: anchor the startup clock at the earliest Rust
    // point, then mark each phase (`startup.*` records on stderr and
    // `<config>/logs/herdr-ui.log`) so spawn→operable stays measurable
    // on the native shell like it was on Electron.
    startup::init();
    startup::mark("app.init");
    // Issue #1085: one product instance per herdr session. Two hoxay
    // processes against one session fight over the operator role and
    // the pane focus, and one of the windows silently stops
    // responding. The guard refuses the second instance; it never
    // touches the owning process or the herdr server (ADR-0039).
    let guard = instance_guard();
    if let Some((instance_lock::InstanceState::AlreadyRunning(pid), _, _)) = guard {
        eprintln!(
            "herdr-ui: another hoxay instance (pid {pid}) already owns this herdr \
             session; not starting a second one"
        );
        return;
    }
    let app = gpui::Application::new().with_assets(agent_identity::AgentIconAssets);
    app.run(|cx: &mut App| {
        let options = window_options();
        startup::mark("window.open");
        match cx.open_window(options, |window, cx| {
            cx.new(|cx| app_view::AppView::live(window, cx))
        }) {
            Ok(handle) => {
                // Shell-spawned instances (capture harnesses, `cargo
                // run`) launch as background processes: without an
                // explicit activate the window orders behind the
                // active app, NSWindowOcclusionState stays hidden and
                // gpui's display link never starts — the window then
                // serves a stale black frame forever.
                cx.activate(true);
                // Conformance transport (issue #809): env-gated
                // JSON-lines stdin channel for state-matched captures;
                // no-op unless HOXAY_UI_RPC is set.
                ui_rpc::start(handle, cx);
            }
            Err(e) => {
                // anyhow Debug prints the full context chain — Display
                // alone shows only the outermost context (e.g.
                // "Creating DirectX renderer") and hides the HRESULT
                // that actually failed (issue #1057).
                eprintln!("herdr-ui: failed to open main window: {e:?}");
                cx.quit();
            }
        }
    });
    // Release the session lock (issue #1085) so the next launch is not
    // held back by this instance's lock. A lock whose owner died is
    // reclaimed by the liveness check anyway, so this is a courtesy, not
    // a correctness requirement.
    if let Some((instance_lock::InstanceState::Acquired, dir, session)) = guard {
        instance_lock::release(&dir, &session);
    }
}
