//! Startup timing probe (issue #609).
//!
//! The spawn→operable contract (≤5 s, `docs/migration/gpui-policy.md`
//! §8) needs a phase breakdown on the native shell the same way the
//! Electron shell emits `startup.*` diag records. This module records
//! monotonic marks from process start through first frame and bridge
//! readiness:
//!
//! - `app.init` — `run()` entry (≈ process spawn + dyld/runtime init)
//! - `window.open` — `gpui::Application::open_window` issued
//! - `bridge.hostStart` / `bridge.hubStart` / `bridge.hubStartDone` —
//!   `BridgeHost` construction and the deferred `SessionHub::start`
//!   (registry refresh + connect kickoff) on its worker thread
//! - `view.construct` — `AppView::live` returned (view + bridge wired)
//! - `view.firstFrame` — first `render()` pass (first operable frame)
//! - `bridge.ready` — first `ready` ServerFrame drained (initial
//!   `session.snapshot` delivered; terminals may now attach)
//!
//! Marks are always recorded in a small in-memory ring (tests and
//! diagnostics read them via [`marks`]/[`take_marks`]). Emission —
//! one JSON line per mark on stderr plus an append to
//! `<config>/logs/herdr-ui.log` — is on by default and disabled with
//! `HERDR_T3_STARTUP_DIAG=0`; the log file lands under the same
//! profile-scoped config dir `persist` uses (`HERDR_T3_CONFIG_DIR`
//! overrides for tests/dev).

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// Bound on the in-memory mark ring — startup emits <10 marks; the cap
/// only guards a hypothetical caller marking in a loop.
const MARK_LIMIT: usize = 64;

/// Env override: `HERDR_T3_STARTUP_DIAG=0` (or `false`) silences
/// emission; any other value (including unset) keeps it on.
pub const STARTUP_DIAG_ENV: &str = "HERDR_T3_STARTUP_DIAG";

/// Log file name inside `<config>/logs/`.
const LOG_FILE: &str = "herdr-ui.log";

static EPOCH: OnceLock<Instant> = OnceLock::new();
static MARKS: OnceLock<Mutex<Vec<(String, u128)>>> = OnceLock::new();

fn marks_slot() -> &'static Mutex<Vec<(String, u128)>> {
    MARKS.get_or_init(|| Mutex::new(Vec::new()))
}

/// The startup epoch — process start as seen by the first `init()`
/// call in [`crate::run`]. Lazily initialized so library/tests callers
/// that never call `init` still get a sane (first-use) epoch.
pub fn epoch() -> Instant {
    *EPOCH.get_or_init(Instant::now)
}

/// Anchor the epoch explicitly — called first thing in `run()` so the
/// clock starts at the earliest point Rust code executes.
pub fn init() {
    let _ = EPOCH.set(Instant::now());
    // #1279: resolve user keybind overrides once and surface patch
    // warnings through the same stderr/profile-log channel.
    let _ = keybinds::effective();
    if !cfg!(test) && diag_enabled() {
        for warning in keybinds::effective_warnings() {
            let line = format!("keybinds: {warning}");
            eprintln!("{line}");
            append_log(&line);
        }
    }
}

/// Milliseconds since [`epoch`].
pub fn elapsed_ms() -> u128 {
    epoch().elapsed().as_millis()
}

/// Whether mark emission (stderr + log file) is enabled — unset or any
/// value other than `0`/`false` keeps the probe on.
pub fn diag_enabled() -> bool {
    diag_value_enabled(std::env::var(STARTUP_DIAG_ENV).ok().as_deref())
}

fn diag_value_enabled(value: Option<&str>) -> bool {
    match value {
        Some(v) => !(v == "0" || v.eq_ignore_ascii_case("false")),
        None => true,
    }
}

/// One `startup.<stage>` mark: record in the ring, then emit a JSON
/// line (`{"stage":"startup.<stage>","ms":N}`) to stderr and the
/// profile log when [`diag_enabled`]. Never fails, never blocks on
/// anything but a tiny append.
pub fn mark(stage: &str) {
    let ms = push_mark(stage);
    // Unit tests record marks but never emit — the profile log and
    // stderr belong to real runs only.
    if cfg!(test) || !diag_enabled() {
        return;
    }
    let line = format_line(stage, ms);
    eprintln!("{line}");
    append_log(&line);
}

/// Record-only half of [`mark`] — tests use this so unit runs never
/// write the profile log or spam stderr.
#[cfg(test)]
fn push_mark_for_test(stage: &str) -> u128 {
    push_mark(stage)
}

fn push_mark(stage: &str) -> u128 {
    let ms = elapsed_ms();
    let mut marks = marks_slot().lock().unwrap();
    if marks.len() >= MARK_LIMIT {
        marks.remove(0);
    }
    marks.push((stage.to_string(), ms));
    ms
}

/// JSON record for one mark — pure for tests.
pub fn format_line(stage: &str, ms: u128) -> String {
    format!(
        "{{\"stage\":\"startup.{}\",\"ms\":{}}}",
        stage.replace('.', "_"),
        ms
    )
}

/// Append one record to `<config>/logs/herdr-ui.log`; best-effort —
/// an unwritable profile must never break startup.
fn append_log(line: &str) {
    let Some(dir) = crate::persist::config_dir() else {
        return;
    };
    let logs = dir.join("logs");
    if std::fs::create_dir_all(&logs).is_err() {
        return;
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(logs.join(LOG_FILE))
    {
        let _ = writeln!(f, "{line}");
    }
}

/// Snapshot of recorded `(stage, ms)` marks in emission order.
pub fn marks() -> Vec<(String, u128)> {
    marks_slot().lock().unwrap().clone()
}

/// Drain the recorded marks — test/diagnostic helper.
pub fn take_marks() -> Vec<(String, u128)> {
    std::mem::take(&mut *marks_slot().lock().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_line_is_compact_json() {
        assert_eq!(
            format_line("view.firstFrame", 42),
            "{\"stage\":\"startup.view_firstFrame\",\"ms\":42}"
        );
    }

    #[test]
    fn marks_record_in_order_with_nondecreasing_ms() {
        take_marks();
        push_mark_for_test("test.a");
        push_mark_for_test("test.b");
        let got = take_marks();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].0, "test.a");
        assert_eq!(got[1].0, "test.b");
        assert!(got[0].1 <= got[1].1);
        // Ring stays bounded even under a mark flood.
        for i in 0..(MARK_LIMIT + 10) {
            push_mark_for_test(&format!("flood.{i}"));
        }
        let got = take_marks();
        assert_eq!(got.len(), MARK_LIMIT);
        assert_eq!(got.last().unwrap().0, format!("flood.{}", MARK_LIMIT + 9));
    }

    #[test]
    fn diag_enabled_defaults_on_and_honors_off_values() {
        assert!(diag_value_enabled(None));
        assert!(diag_value_enabled(Some("1")));
        assert!(diag_value_enabled(Some("true")));
        assert!(!diag_value_enabled(Some("0")));
        assert!(!diag_value_enabled(Some("false")));
        assert!(!diag_value_enabled(Some("FALSE")));
    }
}
