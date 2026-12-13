//! Startup timing probe for the CPUI product host (issue #1003, parent
//! #940; mirrors `herdr-ui/src/startup.rs`, issue #609).
//!
//! The spawn→operable contract (≤5 s, `docs/migration/gpui-policy.md`
//! §8) needs the same phase breakdown on the CPUI shell the GPUI host
//! emits: `app.init` at `run()` entry, `window.open` when the window is
//! requested, `view.firstFrame` on the first `App::ui` pass.
//!
//! Marks are always recorded in a small in-memory ring (tests and
//! diagnostics read them via [`marks`]/[`take_marks`]). Emission — one
//! JSON line per mark on stderr plus an append to
//! `<config>/logs/hoxay-cpui.log` — is on by default and disabled with
//! `HERDR_T3_STARTUP_DIAG=0`.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// Bound on the in-memory mark ring — startup emits <10 marks; the cap
/// only guards a hypothetical caller marking in a loop.
const MARK_LIMIT: usize = 64;

/// Env override: `HERDR_T3_STARTUP_DIAG=0` (or `false`) silences
/// emission; any other value (including unset) keeps it on.
pub const STARTUP_DIAG_ENV: &str = "HERDR_T3_STARTUP_DIAG";

/// Log file name inside `<config>/logs/`.
const LOG_FILE: &str = "hoxay-cpui.log";

static EPOCH: OnceLock<Instant> = OnceLock::new();
static MARKS: OnceLock<Mutex<Vec<(String, u128)>>> = OnceLock::new();

fn marks_slot() -> &'static Mutex<Vec<(String, u128)>> {
    MARKS.get_or_init(|| Mutex::new(Vec::new()))
}

/// The startup epoch — process start as seen by the first `init()`
/// call in the product `main`. Lazily initialized so library/tests
/// callers that never call `init` still get a sane (first-use) epoch.
pub fn epoch() -> Instant {
    *EPOCH.get_or_init(Instant::now)
}

/// Anchor the epoch explicitly — called first thing in `main` so the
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

fn push_mark(stage: &str) -> u128 {
    let ms = elapsed_ms();
    let mut marks = marks_slot().lock().unwrap();
    if marks.len() >= MARK_LIMIT {
        marks.remove(0);
    }
    marks.push((stage.to_string(), ms));
    ms
}

/// JSON record for one mark — pure for tests. Only the stage *name*
/// is sanitized: a `=value` suffix (e.g. `window.scale=1.5`) keeps its
/// dots — fractional DPI is exactly where they matter.
pub fn format_line(stage: &str, ms: u128) -> String {
    let (name, suffix) = stage.split_once('=').unwrap_or((stage, ""));
    let suffix = if suffix.is_empty() {
        String::new()
    } else {
        format!("={suffix}")
    };
    format!(
        "{{\"stage\":\"startup.{}{}\",\"ms\":{}}}",
        name.replace('.', "_"),
        suffix,
        ms
    )
}

/// Profile-scoped config dir — same resolution as `herdr-ui`'s
/// `persist::config_dir` so both native hosts share one profile:
/// `HERDR_T3_CONFIG_DIR` (non-empty) wins, else the platform config
/// location under the `herdr-t3` dir (persisted identifiers keep the
/// wire name per AGENTS.md §1). `pub(crate)` so the forensics probe
/// (issue #1005) resolves the same `<config>/logs/` dump dir.
pub(crate) fn config_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("HERDR_T3_CONFIG_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)?;
    #[cfg(target_os = "macos")]
    {
        Some(home.join("Library").join("Application Support").join("herdr-t3"))
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return Some(PathBuf::from(appdata).join("herdr-t3"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return Some(PathBuf::from(local).join("herdr-t3"));
        }
        Some(home.join("AppData").join("Roaming").join("herdr-t3"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Some(home.join(".config").join("herdr-t3"))
    }
}

/// Append one record to `<config>/logs/hoxay-cpui.log`; best-effort —
/// an unwritable profile must never break startup.
fn append_log(line: &str) {
    let Some(dir) = config_dir() else {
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

/// Append one caller-shaped JSON record to `<config>/logs/hoxay-cpui.log`
/// (issue #1182 runtime identity). Same best-effort contract as
/// [`append_log`]: an unwritable profile never breaks the caller.
/// `record` must already be a complete JSON line (no trailing newline).
pub fn log_record(record: &str) {
    if cfg!(test) || !diag_enabled() {
        return;
    }
    append_log(record);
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
    fn diag_enabled_defaults_on() {
        assert!(diag_value_enabled(None));
        assert!(diag_value_enabled(Some("1")));
        assert!(!diag_value_enabled(Some("0")));
        assert!(!diag_value_enabled(Some("false")));
        assert!(!diag_value_enabled(Some("FALSE")));
    }

    #[test]
    fn marks_record_in_order() {
        take_marks();
        mark("app.init");
        mark("window.open");
        let marks = take_marks();
        assert_eq!(marks.len(), 2);
        assert_eq!(marks[0].0, "app.init");
        assert_eq!(marks[1].0, "window.open");
        assert!(marks[1].1 >= marks[0].1);
    }
}
