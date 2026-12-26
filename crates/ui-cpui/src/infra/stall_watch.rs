//! Blocked-thread stack capture for stall forensics (issue #1288).
//!
//! `forensics.rs` measures UI-thread lag from heartbeat gaps, but the
//! gap is only observed *after* the thread resumes — the dump can say
//! *that* the UI thread stalled, never *what it was doing* while
//! blocked (the #1266 42.7 s startup stall stayed unattributed for
//! exactly this reason). This module runs a watchdog on its own thread
//! that watches a shared liveness atomic (unix ms of the last
//! heartbeat) and, while the UI thread is still stalled, captures
//! platform stack evidence next to `diag.jsonl`:
//!
//! - macOS: `/usr/bin/sample <pid>` — a text call-graph report of every
//!   thread, the blocked UI thread included.
//! - Windows: `MiniDumpWriteDump` (dbghelp, `MiniDumpNormal`) — a small
//!   dump analyzable in WinDbg/Visual Studio.
//! - other platforms: the capture records `unsupported`; the stall
//!   dump path is unchanged.
//!
//! Captures are once-per-stall-episode and globally throttled; a
//! capture failure never affects the app (same contract as
//! `Forensics::write_dump`). `HOXAY_STALL_CAPTURE=0` disables the
//! watchdog entirely.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

/// Watchdog poll cadence — well under [`CAPTURE_LAG_MS`] so the
/// sampler is launched while the thread is still blocked.
const WATCH_POLL_MS: u64 = 250;
/// UI-thread silence beyond this triggers one capture per episode.
/// `HEARTBEAT_MS` is 250 and `STALL_LAG_MS` is 1000; 1500 ms leaves
/// margin for the sampler's own startup while still landing mid-stall.
const CAPTURE_LAG_MS: u64 = 1_500;
/// Minimum spacing between captures across episodes — `sample`/dump
/// writes are heavyweight enough that a flapping stall must not turn
/// the log dir into a write storm.
const MIN_CAPTURE_INTERVAL_MS: u64 = 30_000;
/// `sample` duration in seconds — long enough for a stable call graph
/// on a blocked thread, short enough to finish before short stalls end.
#[cfg(target_os = "macos")]
const SAMPLE_SECONDS: u32 = 2;

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Shared liveness + capture state between the watchdog thread and the
/// forensics probe. The probe writes [`Self::alive_unix_ms`] on every
/// heartbeat; the watchdog reads it. [`Self::last_capture`] holds the
/// most recent capture record so `dump_json` can cite the artifact.
pub struct StallWatch {
    /// Unix ms of the last UI-thread heartbeat — the watchdog's stall
    /// detector. Stays stale exactly while the UI thread is blocked.
    pub alive_unix_ms: Arc<AtomicU64>,
    /// Most recent capture record (`{"at","lagMs","artifact",…}`), read
    /// by `dump_json`; `None` until the first capture.
    pub last_capture: Arc<Mutex<Option<Value>>>,
    /// `diag.jsonl` path — captures and their log lines land beside it.
    log_path: PathBuf,
    poll_ms: u64,
    capture_lag_ms: u64,
    min_interval_ms: u64,
}

impl StallWatch {
    /// Production watchdog for the real dump log. Returns `None` when
    /// disabled (`HOXAY_STALL_CAPTURE=0`) so fixtures and opted-out
    /// runs stay hermetic.
    pub fn production(dump_path: &Path) -> Option<Arc<Self>> {
        if std::env::var("HOXAY_STALL_CAPTURE").is_ok_and(|v| v == "0" || v == "false") {
            return None;
        }
        Some(Self::spawn(
            dump_path.to_path_buf(),
            WATCH_POLL_MS,
            CAPTURE_LAG_MS,
            MIN_CAPTURE_INTERVAL_MS,
        ))
    }

    /// Test constructor — explicit cadence so a blocked-thread test
    /// does not wait seconds for the watchdog to notice.
    #[cfg(test)]
    pub(crate) fn for_test(
        log_path: PathBuf,
        poll_ms: u64,
        capture_lag_ms: u64,
        min_interval_ms: u64,
    ) -> Arc<Self> {
        Self::spawn(log_path, poll_ms, capture_lag_ms, min_interval_ms)
    }

    fn spawn(
        log_path: PathBuf,
        poll_ms: u64,
        capture_lag_ms: u64,
        min_interval_ms: u64,
    ) -> Arc<Self> {
        let watch = Arc::new(Self {
            alive_unix_ms: Arc::new(AtomicU64::new(unix_ms())),
            last_capture: Arc::new(Mutex::new(None)),
            log_path,
            poll_ms,
            capture_lag_ms,
            min_interval_ms,
        });
        let wd = Arc::clone(&watch);
        std::thread::Builder::new()
            .name("forensics-stall-watch".into())
            .spawn(move || wd.run())
            .expect("spawn forensics stall watchdog");
        watch
    }

    fn run(&self) {
        let mut in_episode = false;
        let mut last_capture_unix_ms = 0u64;
        loop {
            std::thread::sleep(Duration::from_millis(self.poll_ms));
            let now = unix_ms();
            let lag = now.saturating_sub(self.alive_unix_ms.load(Ordering::Relaxed));
            if lag < self.capture_lag_ms {
                in_episode = false;
                continue;
            }
            // One capture per stall episode; the interval floor guards
            // against threshold flapping reopening an episode early.
            if in_episode
                || now.saturating_sub(last_capture_unix_ms) < self.min_interval_ms
            {
                continue;
            }
            in_episode = true;
            last_capture_unix_ms = now;
            self.capture(lag, now);
        }
    }

    /// Capture stack evidence for the ongoing stall and log it. All
    /// failures degrade to a `stall_capture` line with `artifact:null`
    /// — diagnostics never break the app.
    fn capture(&self, lag_ms: u64, now_unix_ms: u64) {
        let artifact = capture_artifact(&self.log_path, now_unix_ms);
        let mut record = json!({
            "kind": "stall_capture",
            "reason": "ui_thread_blocked",
            "at": now_unix_ms,
            "lagMs": lag_ms,
            "pid": std::process::id(),
            "artifact": artifact.as_ref().map(|p| p.to_string_lossy().to_string()),
        });
        if let Some(obj) = record.as_object_mut() {
            obj.insert("capture".into(), json!(capture_backend()));
        }
        append_jsonl(&self.log_path, &record);
        if let Ok(mut slot) = self.last_capture.lock() {
            *slot = Some(record);
        }
    }
}

/// Which backend produced the artifact — recorded in the log line so
/// post-hoc analysis knows what it is reading.
fn capture_backend() -> &'static str {
    if cfg!(target_os = "macos") {
        "sample"
    } else if cfg!(target_os = "windows") {
        "minidump"
    } else {
        "unsupported"
    }
}

/// Run the platform capture and return the artifact path, or `None`
/// on unsupported platforms / failure.
fn capture_artifact(log_path: &Path, now_unix_ms: u64) -> Option<PathBuf> {
    let dir = log_path.parent()?;
    // The log dir may not exist yet on a stall during early startup —
    // `append_jsonl` creates it, but the artifact write happens first.
    std::fs::create_dir_all(dir).ok()?;
    let stamp = now_unix_ms / 1000;
    #[cfg(target_os = "macos")]
    {
        sample_capture(dir, stamp)
    }
    #[cfg(target_os = "windows")]
    {
        minidump_capture(dir, stamp)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (dir, stamp);
        None
    }
}

/// Append one JSON line to the diag log — the same file `write_dump`
/// uses, written from the watchdog thread (outside the `Forensics`
/// mutex, so a blocked UI thread cannot delay it).
fn append_jsonl(path: &Path, value: &Value) {
    use std::io::Write;
    let Ok(line) = serde_json::to_string(value) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{line}");
    }
}

/* ------------------------------ macOS -------------------------------- */

/// `/usr/bin/sample <pid> <secs>` prints the call-graph report on
/// stdout and also drops a copy under `/tmp`; we keep stdout as the
/// artifact so the evidence sits beside `diag.jsonl` where the stall
/// dumps already live. On failure we fall back to the `/tmp` path
/// `sample` reports on stderr.
#[cfg(target_os = "macos")]
fn sample_capture(dir: &Path, stamp: u64) -> Option<PathBuf> {
    let out = std::process::Command::new("/usr/bin/sample")
        .arg(std::process::id().to_string())
        .arg(SAMPLE_SECONDS.to_string())
        .output()
        .ok()?;
    let dest = dir.join(format!("stall-sample-{stamp}.txt"));
    if !out.stdout.is_empty() && std::fs::write(&dest, &out.stdout).is_ok() {
        return Some(dest);
    }
    // Fallback: stderr carries "Sample analysis of process N written
    // to file /tmp/….sample.txt" when stdout is not a report.
    let stderr = String::from_utf8_lossy(&out.stderr);
    let written = stderr
        .lines()
        .find_map(|l| l.rsplit("written to file ").next())
        .map(str::trim)
        .filter(|p| !p.is_empty())?;
    let src = PathBuf::from(written);
    std::fs::copy(&src, &dest).ok().map(|_| dest)
}

/* ----------------------------- Windows ------------------------------- */

/// `MiniDumpWriteDump` with `MiniDumpNormal` — thread contexts and
/// stacks for every thread, no full memory. The dump is written by
/// dbghelp (system DLL) directly to the artifact path.
#[cfg(target_os = "windows")]
fn minidump_capture(dir: &Path, stamp: u64) -> Option<PathBuf> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Diagnostics::Debug::{
        MiniDumpNormal, MiniDumpWriteDump,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let dest = dir.join(format!("stall-{stamp}.dmp"));
    let file = std::fs::File::create(&dest).ok()?;
    let file_handle = file.as_raw_handle() as HANDLE;
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle valid for the
    // calling process; `file_handle` is a live write handle owned by
    // `file`, which outlives the call; the optional parameters are
    // null (no exception context / user streams / callback).
    let ok = unsafe {
        MiniDumpWriteDump(
            GetCurrentProcess(),
            std::process::id(),
            file_handle,
            MiniDumpNormal,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    if ok == 0 {
        let _ = std::fs::remove_file(&dest);
        return None;
    }
    Some(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The acceptance test for #1288: simulate the UI thread going
    /// silent (the liveness atomic stops advancing — exactly what a
    /// blocked heartbeat looks like to the watchdog) and verify a real
    /// stack artifact lands beside the log. On macOS this exercises
    /// the actual `/usr/bin/sample` path against this test process.
    #[test]
    fn blocked_ui_thread_produces_stack_artifact() {
        let dir = std::env::temp_dir().join(format!("stall-watch-test-{}", std::process::id()));
        let log = dir.join("diag.jsonl");
        let watch = StallWatch::for_test(log.clone(), 20, 60, 10);

        // "UI thread": refresh liveness for a moment, then go silent —
        // the watchdog must see the gap and capture while "blocked".
        let alive = Arc::clone(&watch.alive_unix_ms);
        let ui = std::thread::spawn(move || {
            for _ in 0..5 {
                alive.store(unix_ms(), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(15));
            }
            // Blocked: no stores. Watchdog poll is 20 ms, lag trigger 60 ms.
            std::thread::sleep(Duration::from_millis(800));
        });

        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let artifact = loop {
            if let Some(cap) = watch.last_capture.lock().unwrap().clone() {
                break cap["artifact"].as_str().map(str::to_string);
            }
            assert!(std::time::Instant::now() < deadline, "watchdog never captured");
            std::thread::sleep(Duration::from_millis(25));
        };
        ui.join().unwrap();

        // The log line exists regardless of platform support.
        let log_text = std::fs::read_to_string(&log).expect("diag.jsonl written");
        assert!(log_text.contains("\"kind\":\"stall_capture\""), "{log_text}");
        assert!(log_text.contains("\"reason\":\"ui_thread_blocked\""), "{log_text}");

        #[cfg(target_os = "macos")]
        {
            let artifact = artifact.expect("macOS capture must produce an artifact");
            let text = std::fs::read_to_string(&artifact).expect("artifact readable");
            assert!(text.contains("Call graph"), "sample report missing call graph");
            assert!(text.contains("Binary Images"), "sample report incomplete");
        }
        #[cfg(not(target_os = "macos"))]
        {
            // Windows produces a .dmp; other platforms record
            // `artifact:null` — either way the log contract holds.
            let _ = artifact;
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A healthy UI thread (liveness keeps refreshing) must never
    /// trigger a capture.
    #[test]
    fn live_ui_thread_never_captures() {
        let dir = std::env::temp_dir().join(format!("stall-watch-live-{}", std::process::id()));
        let log = dir.join("diag.jsonl");
        let watch = StallWatch::for_test(log.clone(), 20, 60, 10);
        let alive = Arc::clone(&watch.alive_unix_ms);
        let stop = Arc::new(AtomicU64::new(0));
        let stop2 = Arc::clone(&stop);
        let ui = std::thread::spawn(move || {
            while stop2.load(Ordering::Relaxed) == 0 {
                alive.store(unix_ms(), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        std::thread::sleep(Duration::from_millis(300));
        stop.store(1, Ordering::Relaxed);
        ui.join().unwrap();
        assert!(watch.last_capture.lock().unwrap().is_none());
        assert!(!log.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
