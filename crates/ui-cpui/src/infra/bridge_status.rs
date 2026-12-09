//! `bridge-status.json` writer — the CPUI analogue of the Electron
//! Main-process `reportStatus()` (`desktop/main.ts`, issue #1129).
//!
//! pc-setup's `hoxay/verify.sh --live` proves the GUI bridge reached
//! herdr by reading `<userData>/bridge-status.json` — a status-only
//! file (`{ok, detail, at, herdr}`) that grants no control. The CPUI
//! host resolves the same profile config dir (`startup::config_dir`,
//! `herdr-t3` wire name kept) so the file lands where the verify
//! fallback already looks.
//!
//! Contract parity with `reportStatus`:
//! - initial state `{ok:false, detail:"starting"}` until the first
//!   local `ready`/`snapshot` frame reports pane/workspace counts;
//! - a failed local `boot`/`bridge-health` `rpc_result` flips `ok`
//!   back to `false` with the error message as `detail`;
//! - the file is rewritten every 30 s so `at` stays fresh while the
//!   app runs (the verify freshness window is 300 s) and immediately
//!   on state changes.
//!
//! Best-effort like the Electron writer: an unwritable profile must
//! never break the app, and diagnostics carry no payloads — counts
//! and error messages only.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::json;

use crate::startup;

/// Rewrite cadence — Electron `setInterval(reportStatus, 30_000)`.
const WRITE_INTERVAL: Duration = Duration::from_secs(30);
/// File name inside the profile config dir.
const STATUS_FILE: &str = "bridge-status.json";

#[derive(Debug)]
struct StatusState {
    ok: bool,
    detail: String,
}

/// Shared status writer owned by [`crate::bridge_host::BridgeHost`].
/// The writer thread holds clones of `state`/`changed`; the host only
/// ever calls [`BridgeStatus::note_ok`]/[`BridgeStatus::note_err`].
pub struct BridgeStatus {
    state: Arc<Mutex<StatusState>>,
    changed: Arc<Condvar>,
    /// `None` disables file output entirely (tests/fixtures).
    path: Option<PathBuf>,
    /// `herdr_socket_path()` captured at start — the API endpoint the
    /// local session connects through (`HERDR_SOCKET` aware).
    herdr: String,
}

impl BridgeStatus {
    /// Production writer: resolves the profile config dir and spawns
    /// the 30 s refresh thread. Without a config dir the writer is
    /// inert — state is still tracked so callers stay unconditional.
    pub fn start() -> Self {
        let path = startup::config_dir().map(|d| d.join(STATUS_FILE));
        Self::with_path(path, herdr_bridge::herdr_socket_path())
    }

    /// In-memory writer — no file, no thread (tests).
    pub fn detached() -> Self {
        Self {
            state: Arc::new(Mutex::new(StatusState {
                ok: false,
                detail: "starting".to_string(),
            })),
            changed: Arc::new(Condvar::new()),
            path: None,
            herdr: String::new(),
        }
    }

    fn with_path(path: Option<PathBuf>, herdr: String) -> Self {
        let status = Self {
            state: Arc::new(Mutex::new(StatusState {
                ok: false,
                detail: "starting".to_string(),
            })),
            changed: Arc::new(Condvar::new()),
            path,
            herdr,
        };
        if let Some(path) = status.path.clone() {
            let state = Arc::clone(&status.state);
            let changed = Arc::clone(&status.changed);
            let herdr = status.herdr.clone();
            std::thread::spawn(move || writer_loop(state, changed, path, herdr));
        }
        status
    }

    /// `reportStatus(true, detail)` — a local `ready`/`snapshot`
    /// frame landed ("N panes, M workspaces").
    pub fn note_ok(&self, detail: impl Into<String>) {
        self.set(true, detail.into());
    }

    /// `reportStatus(false, detail)` — a local `boot`/`bridge-health`
    /// failure or a local snapshot parse error.
    pub fn note_err(&self, detail: impl Into<String>) {
        self.set(false, detail.into());
    }

    fn set(&self, ok: bool, detail: String) {
        let mut state = self.state.lock().unwrap();
        if state.ok == ok && state.detail == detail {
            return;
        }
        state.ok = ok;
        state.detail = detail;
        self.changed.notify_one();
    }

    /// Current document minus `at` — test/diagnostic view of what the
    /// next write would emit.
    #[cfg(test)]
    fn doc(&self) -> serde_json::Value {
        let state = self.state.lock().unwrap();
        json!({
            "ok": state.ok,
            "detail": state.detail,
            "herdr": self.herdr,
        })
    }
}

/// Write → wait(notify | 30 s) → write … The first write lands
/// immediately so the file exists before the first refresh tick.
fn writer_loop(
    state: Arc<Mutex<StatusState>>,
    changed: Arc<Condvar>,
    path: PathBuf,
    herdr: String,
) {
    let mut guard = state.lock().unwrap();
    loop {
        write_status(&path, &herdr, &guard);
        let (g, _) = changed.wait_timeout(guard, WRITE_INTERVAL).unwrap();
        guard = g;
    }
}

/// One status write — tmp file + rename so a concurrent `verify.sh`
/// read never sees a torn document. Best-effort: IO errors are
/// swallowed (diagnostics must never break the app).
fn write_status(path: &Path, herdr: &str, state: &StatusState) {
    let Some(parent) = path.parent() else { return };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let doc = json!({
        "ok": state.ok,
        "detail": state.detail,
        "at": iso8601_unix_ms(unix_ms_now()),
        "herdr": herdr,
    });
    let tmp = path.with_file_name(format!(
        "{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or(STATUS_FILE)
    ));
    if std::fs::write(&tmp, doc.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Unix-ms → `YYYY-MM-DDTHH:MM:SS.mmmZ` (the `Date::toISOString()`
/// shape `verify.sh` parses). Civil-from-days conversion — no
/// datetime dependency for one timestamp.
fn iso8601_unix_ms(unix_ms: u64) -> String {
    let secs = unix_ms / 1000;
    let ms = unix_ms % 1000;
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let (h, m, s) = (sod / 3600, (sod % 3600) / 60, sod % 60);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}.{ms:03}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso8601_epoch() {
        assert_eq!(iso8601_unix_ms(0), "1970-01-01T00:00:00.000Z");
    }

    #[test]
    fn iso8601_known_instant() {
        // 2023-11-14T22:13:20.000Z
        assert_eq!(iso8601_unix_ms(1_700_000_000_000), "2023-11-14T22:13:20.000Z");
    }

    #[test]
    fn iso8601_millis() {
        assert_eq!(iso8601_unix_ms(1_700_000_000_042), "2023-11-14T22:13:20.042Z");
    }

    #[test]
    fn note_transitions_update_doc() {
        let s = BridgeStatus::detached();
        assert_eq!(s.doc()["ok"], json!(false));
        assert_eq!(s.doc()["detail"], json!("starting"));
        s.note_ok("3 panes, 2 workspaces");
        assert_eq!(s.doc()["ok"], json!(true));
        assert_eq!(s.doc()["detail"], json!("3 panes, 2 workspaces"));
        s.note_err("herdr unreachable");
        assert_eq!(s.doc()["ok"], json!(false));
        assert_eq!(s.doc()["detail"], json!("herdr unreachable"));
    }

    #[test]
    fn write_status_emits_contract_shape() {
        let dir = std::env::temp_dir().join(format!(
            "hoxay-bridge-status-test-{}-{}",
            std::process::id(),
            unix_ms_now()
        ));
        let path = dir.join(STATUS_FILE);
        write_status(&path, "/tmp/herdr.sock", &StatusState {
            ok: true,
            detail: "1 panes, 1 workspaces".to_string(),
        });
        let text = std::fs::read_to_string(&path).unwrap();
        let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(doc["ok"], json!(true));
        assert_eq!(doc["detail"], json!("1 panes, 1 workspaces"));
        assert_eq!(doc["herdr"], json!("/tmp/herdr.sock"));
        let at = doc["at"].as_str().unwrap();
        assert_eq!(at.len(), 24);
        assert!(at.ends_with('Z'));
        assert!(at[4..5].eq("-"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
