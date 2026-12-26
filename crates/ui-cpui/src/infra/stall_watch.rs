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
use std::sync::{mpsc, Arc, Mutex};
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
    stop: Option<mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Unix ms of the last UI-thread heartbeat — the watchdog's stall
    /// detector. Stays stale exactly while the UI thread is blocked.
    pub alive_unix_ms: Arc<AtomicU64>,
    /// Most recent capture record (`{"at","lagMs","artifact",…}`), read
    /// by `dump_json`; `None` until the first capture.
    pub last_capture: Arc<Mutex<Option<Value>>>,
}

impl Drop for StallWatch {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Monitor {
    alive_unix_ms: Arc<AtomicU64>,
    last_capture: Arc<Mutex<Option<Value>>>,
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
        let (stop, rx) = mpsc::channel();
        let mut watch = Self {
            stop: Some(stop),
            thread: None,
            alive_unix_ms: Arc::new(AtomicU64::new(unix_ms())),
            last_capture: Arc::new(Mutex::new(None)),
        };
        let wd = Monitor {
            alive_unix_ms: watch.alive_unix_ms.clone(),
            last_capture: watch.last_capture.clone(),
            log_path,
            poll_ms,
            capture_lag_ms,
            min_interval_ms,
        };
        watch.thread = Some(
            std::thread::Builder::new()
                .name("forensics-stall-watch".into())
                .spawn(move || wd.run(rx, unix_ms, capture_artifact))
                .expect("spawn forensics stall watchdog"),
        );
        Arc::new(watch)
    }
}

impl Monitor {
    fn run(
        &self,
        stop: mpsc::Receiver<()>,
        mut clock: impl FnMut() -> u64,
        mut collect: impl FnMut(&Path, u64) -> Option<PathBuf>,
    ) {
        let mut captured_heartbeat = None;
        let mut last_capture_unix_ms = 0u64;
        while let Err(mpsc::RecvTimeoutError::Timeout) =
            stop.recv_timeout(Duration::from_millis(self.poll_ms))
        {
            let now = clock();
            let heartbeat = self.alive_unix_ms.load(Ordering::Relaxed);
            let lag = now.saturating_sub(heartbeat);
            if lag < self.capture_lag_ms {
                continue;
            }
            // A heartbeat during a slow capture ends the old episode
            // even if the next poll already observes another stall.
            if captured_heartbeat == Some(heartbeat)
                || now.saturating_sub(last_capture_unix_ms) < self.min_interval_ms
            {
                continue;
            }
            captured_heartbeat = Some(heartbeat);
            last_capture_unix_ms = now;
            let started = std::time::Instant::now();
            let artifact = collect(&self.log_path, now);
            self.record(lag, now, artifact, started.elapsed());
        }
    }

    /// Capture stack evidence for the ongoing stall and log it. All
    /// failures degrade to a `stall_capture` line with `artifact:null`
    /// — diagnostics never break the app.
    fn record(&self, lag_ms: u64, now_unix_ms: u64, artifact: Option<PathBuf>, elapsed: Duration) {
        let mut record = json!({
            "kind": "stall_capture",
            "reason": "ui_thread_blocked",
            "at": now_unix_ms,
            "lagMs": lag_ms,
            "captureMs": elapsed.as_millis() as u64,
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

/// Direct sample to our own file. Never interpret diagnostics as a path.
#[cfg(target_os = "macos")]
fn sample_capture(dir: &Path, stamp: u64) -> Option<PathBuf> {
    let mut cmd = std::process::Command::new("/usr/bin/sample");
    cmd.arg(std::process::id().to_string())
        .arg(SAMPLE_SECONDS.to_string())
        .arg("-file");
    collect_report(cmd, dir, stamp, Duration::from_secs(9))
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn collect_report(
    mut command: std::process::Command,
    dir: &Path,
    stamp: u64,
    limit: Duration,
) -> Option<PathBuf> {
    use std::process::Stdio;
    let dest = dir.join(format!("stall-sample-{}-{stamp}.txt", std::process::id()));
    let partial = dest.with_extension("partial");
    let mut child = command
        .arg(&partial)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + limit;
    let success = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    if success
        && std::fs::read_to_string(&partial)
            .is_ok_and(|text| text.contains("Call graph") && text.contains("Binary Images"))
        && std::fs::rename(&partial, &dest).is_ok()
    {
        Some(dest)
    } else {
        let _ = std::fs::remove_file(partial);
        None
    }
}

/* ----------------------------- Windows ------------------------------- */

/// `MiniDumpWriteDump` with `MiniDumpNormal` — thread contexts and
/// stacks for every thread, no full memory. The dump is written by
/// dbghelp (system DLL) directly to the artifact path.
#[cfg(target_os = "windows")]
fn minidump_capture(dir: &Path, stamp: u64) -> Option<PathBuf> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Diagnostics::Debug::{MiniDumpNormal, MiniDumpWriteDump};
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

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "stall-{name}-{}-{}",
                std::process::id(),
                unix_ms()
            ));
            std::fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn timeout_records_null_then_captures_next_episode() {
        let dir = Scratch::new("recovery");
        let log = dir.0.join("diag.jsonl");
        let monitor = Monitor {
            alive_unix_ms: Arc::new(AtomicU64::new(0)),
            last_capture: Arc::new(Mutex::new(None)),
            log_path: log.clone(),
            poll_ms: 10,
            capture_lag_ms: 80,
            min_interval_ms: 10,
        };
        let (tx, rx) = mpsc::channel();
        let (done, wait) = mpsc::channel::<()>();
        let deadline = std::thread::spawn(move || {
            let _ = wait.recv_timeout(Duration::from_secs(5));
            drop(tx);
        });
        let mut calls = 0;
        monitor.run(rx, unix_ms, |_, stamp| {
            calls += 1;
            let mut cmd = std::process::Command::new("/bin/sh");
            let script = if calls == 1 {
                "exec sleep 30"
            } else {
                done.send(()).unwrap();
                "echo 'Call graph Binary Images' > \"$1\""
            };
            cmd.args(["-c", script, "fixture"]);
            let report = collect_report(cmd, &dir.0, stamp, Duration::from_millis(500));
            monitor.alive_unix_ms.store(unix_ms(), Ordering::Relaxed);
            report
        });
        deadline.join().unwrap();
        let records: Vec<Value> = std::fs::read_to_string(log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0]["kind"], "stall_capture");
        assert!(records[0]["artifact"].is_null());
        assert!(records[1]["artifact"].is_string());
    }

    #[cfg(unix)]
    #[test]
    fn only_complete_owned_reports_survive() {
        let dir = Scratch::new("fixture");
        for script in [
            "echo partial > \"$1\"; exec sleep 30",
            "echo 'Call graph Binary Images' > \"$1\"; exit 7",
            "printf 'noise\\nwritten to file /dev/null\\n' >&2",
            "echo incomplete > \"$1\"",
        ] {
            let mut cmd = std::process::Command::new("/bin/sh");
            cmd.args(["-c", script, "fixture"]);
            assert!(collect_report(cmd, &dir.0, 1, Duration::from_millis(500)).is_none());
            assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0);
        }
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args([
            "-c",
            "printf 'noise\\nmore\\n' >&2; echo 'Call graph Binary Images' > \"$1\"",
            "fixture",
        ]);
        assert!(collect_report(cmd, &dir.0, 2, Duration::from_secs(2)).is_some());
    }

    /// The acceptance test for #1288: simulate the UI thread going
    /// silent (the liveness atomic stops advancing — exactly what a
    /// blocked heartbeat looks like to the watchdog) and verify a real
    /// stack artifact lands beside the log. On macOS this exercises
    /// the actual `/usr/bin/sample` path against this test process.
    #[test]
    fn blocked_ui_thread_produces_stack_artifact() {
        let dir = Scratch::new("blocked");
        let log = dir.0.join("diag.jsonl");
        let watch = StallWatch::for_test(log.clone(), 20, 60, 10);

        // "UI thread": refresh liveness for a moment, then go silent —
        // the watchdog must see the gap and capture while "blocked".
        let alive = Arc::clone(&watch.alive_unix_ms);
        {
            for _ in 0..5 {
                alive.store(unix_ms(), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(15));
            }
            // Blocked: no stores. Watchdog poll is 20 ms, lag trigger 60 ms.
        }

        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let artifact = loop {
            if let Some(cap) = watch.last_capture.lock().unwrap().clone() {
                break cap["artifact"].as_str().map(str::to_string);
            }
            assert!(
                std::time::Instant::now() < deadline,
                "watchdog never captured"
            );
            std::thread::sleep(Duration::from_millis(25));
        };
        drop(watch);

        // The log line exists regardless of platform support.
        let log_text = std::fs::read_to_string(&log).expect("diag.jsonl written");
        assert!(
            log_text.contains("\"kind\":\"stall_capture\""),
            "{log_text}"
        );
        assert!(
            log_text.contains("\"reason\":\"ui_thread_blocked\""),
            "{log_text}"
        );

        #[cfg(target_os = "macos")]
        {
            let artifact = artifact.expect("macOS capture must produce an artifact");
            let text = std::fs::read_to_string(&artifact).expect("artifact readable");
            assert!(
                text.contains("Call graph"),
                "sample report missing call graph"
            );
            assert!(text.contains("Binary Images"), "sample report incomplete");
        }
        #[cfg(not(target_os = "macos"))]
        {
            // Windows produces a .dmp; other platforms record
            // `artifact:null` — either way the log contract holds.
            let _ = artifact;
        }
    }

    /// A healthy UI thread (liveness keeps refreshing) must never
    /// trigger a capture.
    #[test]
    fn live_ui_thread_never_captures() {
        let dir = Scratch::new("live");
        let log = dir.0.join("diag.jsonl");
        // Drive the heartbeat and poll from the same logical timeline:
        // real sample can suspend sibling threads longer than 60 ms.
        let monitor = Monitor {
            alive_unix_ms: Arc::new(AtomicU64::new(0)),
            last_capture: Arc::new(Mutex::new(None)),
            log_path: log.clone(),
            poll_ms: 20,
            capture_lag_ms: 60,
            min_interval_ms: 10,
        };
        let (tx, rx) = mpsc::channel();
        let mut now = 0;
        monitor.run(
            rx,
            || {
                now += 20;
                monitor.alive_unix_ms.store(now - 10, Ordering::Relaxed);
                if now == 300 {
                    tx.send(()).unwrap();
                }
                now
            },
            |_, _| panic!("healthy heartbeat triggered capture"),
        );
        assert!(monitor.last_capture.lock().unwrap().is_none());
        assert!(!log.exists());
    }

    #[test]
    fn dropping_watch_joins_the_monitor() {
        let dir = Scratch::new("shutdown");
        let watch = StallWatch::for_test(dir.0.join("diag.jsonl"), 20, 60, 10);
        let alive = Arc::clone(&watch.alive_unix_ms);
        drop(watch);
        assert_eq!(Arc::strong_count(&alive), 1);
    }
}
