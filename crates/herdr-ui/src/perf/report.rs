//! `herdr-t3/perf-gpui` v1 report emitter (issue #791) — the missing
//! producer half of the GPUI product-path perf contract (schema +
//! validator: `scripts/schema/perf-gpui.ts`, issue #621; program
//! #416/#425; live legs deferred from #688 land here).
//!
//! # Design
//!
//! `Forensics` collects timestamped perf rings (frame intervals,
//! input→paint latencies, settled-RPC events, 1 Hz resource samples,
//! delivery/attach counters — see `forensics::PerfState`). This module
//! assembles them into the versioned report JSON and writes it
//! atomically at a fixed cadence while `HOXAY_PERF_REPORT=<path>` is
//! set, so a driver can kill the app at any point and still read the
//! last complete snapshot.
//!
//! # Legs emitted (v1, honest subset)
//!
//! - `startup` — `startup_ms` from the `view.firstFrame` mark
//!   (process start → first presented frame). Omitted when the mark
//!   never landed (fixture mounts).
//! - `idle` — window `[probe start, first activity)`, where activity
//!   is the first user input or navigation (`PerfState::activity_at`).
//!   Frame intervals, input→paint latencies and resource samples are
//!   filtered to the window; RPC counts likewise. This is the
//!   "no workload" baseline leg — once the user touches the app the
//!   window freezes and later reports keep replaying it.
//! - `longrun` — whole-run stability: ≥2 resource samples with
//!   least-squares RSS slope, peak RSS, per-sample cpu%.
//! - `storm`/`switch`/`terminal_io`/`hidden` — emitted only for leg
//!   windows the env-gated workload driver (`HOXAY_PERF_SCENARIO`,
//!   `perf_driver.rs`, issue #796) bracketed in `Forensics`. Frame
//!   legs reuse the idle-leg field set filtered to the window; the
//!   `switch` leg adds `switch_latency` percentiles (switch issue →
//!   first `render()`); delivery legs emit counter deltas captured at
//!   both window edges plus per-method `rpc_counts` diffs. Per the
//!   schema's "omit unmeasured" rule a scenario that never ran — or
//!   ran but produced no evidence (e.g. zero switch latencies) —
//!   leaves its leg absent.
//!
//! Native semantics mapping (documented in `docs/migration/
//! performance-baseline.md`):
//! - `frames.*` — intervals between `render()` passes, gaps >1 s
//!   dropped (the rAF-interval analogue).
//! - `longtask_*` — frames whose interval exceeded the 16.7 ms budget
//!   (`PERF_FRAME_BUDGET_MS`); there is no DOM Long Tasks API.
//! - `input_paint` — trusted input dispatch → next `render()` pass
//!   (the next-rAF flush analogue; not photon-present).
//! - `cpu_utilization_pct` — process CPU-time delta over window ÷
//!   wall span ÷ logical CPUs × 100 (the Electron `cpuDeltaSec`
//!   formula).
//! - `heap_mb` — aggregate session-probe bytes (`MemoryHost`
//!   `budget.total_bytes`) high-water within the window.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::forensics::{self, PerfCounters, PerfLeg, PerfSample, PerfSnapshot};

/// Environment variable carrying the report output path. Unset or
/// empty disables the emitter entirely (zero cost).
pub const PERF_REPORT_ENV: &str = "HOXAY_PERF_REPORT";
/// Environment variable overriding the write cadence (default 5 s).
pub const PERF_REPORT_INTERVAL_ENV: &str = "HOXAY_PERF_REPORT_INTERVAL_MS";
const DEFAULT_INTERVAL: Duration = Duration::from_secs(5);

/// Resolved emitter configuration — `None` when the env var is unset.
#[derive(Debug, Clone)]
pub struct PerfReportConfig {
    pub path: PathBuf,
    pub interval: Duration,
}

impl PerfReportConfig {
    /// Read `HOXAY_PERF_REPORT` (+ optional interval override). Invalid
    /// intervals fall back to the default rather than disabling the
    /// emitter — a typo'd cadence should not silently drop the report.
    pub fn from_env() -> Option<Self> {
        let path = std::env::var(PERF_REPORT_ENV).ok()?;
        let path = path.trim();
        if path.is_empty() {
            return None;
        }
        let interval = std::env::var(PERF_REPORT_INTERVAL_ENV)
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|ms| *ms >= 250)
            .map(Duration::from_millis)
            .unwrap_or(DEFAULT_INTERVAL);
        Some(Self {
            path: PathBuf::from(path),
            interval,
        })
    }
}

/* ------------------------- report assembly --------------------------- */

/// Inputs the assembly needs beyond the perf rings — all gathered by
/// the caller on the UI thread (the heartbeat task has `&mut AppView`).
pub struct ReportInputs<'a> {
    pub snapshot: &'a PerfSnapshot,
    /// `MemoryHost::diagnostics_json()` value (`{memory, budget}`) —
    /// becomes each memory block's `host` member.
    pub memory_host: Option<&'a Value>,
    /// `startup::marks()` snapshot — supplies `startup_ms`.
    pub marks: &'a [(String, u128)],
    /// Wall-clock unix ms at assembly time (`generated_at` derives).
    pub now_unix_ms: u64,
    /// Logical CPU count for utilization normalization.
    pub cpu_count: usize,
    /// `HOXAY_PERF_SCENARIO` label for the `workload` block —
    /// `"unattended"` when no driver ran (issue #796).
    pub scenario: &'a str,
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p / 100.0).ceil() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

/// Frame-window stats over `(end_ms, interval_ms)` pairs filtered to
/// `start < end_ts <= window_end` — the `perf-frame` window field
/// names. The start bound keeps leg windows from absorbing frames
/// that merely *landed* inside them but measured pre-window time
/// (issue #796).
fn frame_fields(
    intervals: &[(u64, u64)],
    window_start: u64,
    window_end: u64,
) -> (Value, u64, u64, u64) {
    let mut vals: Vec<f64> = intervals
        .iter()
        .filter(|(end, _)| *end > window_start && *end <= window_end)
        .map(|(_, d)| *d as f64)
        .collect();
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let over: Vec<f64> = vals
        .iter()
        .copied()
        .filter(|v| *v > forensics::PERF_FRAME_BUDGET_MS as f64)
        .collect();
    let pct_over = if vals.is_empty() {
        0.0
    } else {
        over.len() as f64 / vals.len() as f64 * 100.0
    };
    let frames = json!({
        "count": vals.len(),
        "p50": percentile(&vals, 50.0),
        "p95": percentile(&vals, 95.0),
        "p99": percentile(&vals, 99.0),
        "pct_over_16_7": pct_over,
    });
    let longtask_total: f64 = over.iter().sum();
    let longtask_max = over.iter().copied().fold(0.0, f64::max);
    (frames, over.len() as u64, longtask_total as u64, longtask_max as u64)
}

fn latency_percentiles(values: &[f64]) -> Option<Value> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some(json!({
        "p50": percentile(&sorted, 50.0),
        "p95": percentile(&sorted, 95.0),
        "p99": percentile(&sorted, 99.0),
    }))
}

/// Resource samples inside `[window_start, window_end]` (ms, probe
/// uptime). Returns (samples, cpu_delta_ms, span_ms).
fn window_samples(
    samples: &[PerfSample],
    window_start: u64,
    window_end: u64,
) -> (Vec<PerfSample>, Option<u64>, u64) {
    let in_window: Vec<PerfSample> = samples
        .iter()
        .copied()
        .filter(|s| s.t >= window_start && s.t <= window_end)
        .collect();
    let cpu_delta = match (in_window.first(), in_window.last()) {
        (Some(a), Some(b)) => match (a.cpu_ms, b.cpu_ms) {
            (Some(x), Some(y)) => Some(y.saturating_sub(x)),
            _ => None,
        },
        _ => None,
    };
    let span = match (in_window.first(), in_window.last()) {
        (Some(f), Some(l)) => l.t.saturating_sub(f.t),
        _ => 0,
    };
    (in_window, cpu_delta, span)
}

fn memory_block(
    samples: &[PerfSample],
    host: Option<&Value>,
) -> Option<Value> {
    let rss = samples.iter().rev().find_map(|s| s.rss_mb);
    let heap = samples.iter().filter_map(|s| s.heap_mb).max();
    if rss.is_none() && heap.is_none() && host.is_none() {
        return None;
    }
    let mut block = Map::new();
    block.insert(
        "rss_mb".into(),
        rss.map(Value::from).unwrap_or(Value::Null),
    );
    block.insert(
        "heap_mb".into(),
        heap.map(Value::from).unwrap_or(Value::Null),
    );
    if let Some(h) = host {
        block.insert("host".into(), h.clone());
    }
    Some(Value::Object(block))
}

/// Least-squares slope of rss_mb over sample times (minutes).
fn rss_slope_mb_per_min(samples: &[PerfSample]) -> Option<f64> {
    let pts: Vec<(f64, f64)> = samples
        .iter()
        .filter_map(|s| s.rss_mb.map(|r| (s.t as f64 / 60_000.0, r as f64)))
        .collect();
    if pts.len() < 2 {
        return None;
    }
    let n = pts.len() as f64;
    let sx: f64 = pts.iter().map(|p| p.0).sum();
    let sy: f64 = pts.iter().map(|p| p.1).sum();
    let sxx: f64 = pts.iter().map(|p| p.0 * p.0).sum();
    let sxy: f64 = pts.iter().map(|p| p.0 * p.1).sum();
    let denom = n * sxx - sx * sx;
    if denom.abs() < f64::EPSILON {
        return None;
    }
    Some((n * sxy - sx * sy) / denom)
}

fn iso_unix_ms(unix_ms: u64) -> String {
    // Unix ms → ISO-8601 UTC without a datetime dep: civil-from-days.
    let secs = unix_ms / 1000;
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let (hh, mm, ss) = (sod / 3600, (sod % 3600) / 60, sod % 60);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{:03}Z", unix_ms % 1000)
}

fn host_block() -> Value {
    let mut host = Map::new();
    host.insert("platform".into(), json!(std::env::consts::OS));
    host.insert("arch".into(), json!(std::env::consts::ARCH));
    if let Some(n) = std::thread::available_parallelism().ok().map(|n| n.get()) {
        host.insert("cpu_count".into(), json!(n));
    }
    if let Some(total) = terminal_render::os_mem::total_memory_bytes() {
        host.insert("mem_total_bytes".into(), json!(total));
        host.insert("mem_total_mb".into(), json!(total / (1024 * 1024)));
    }
    if let Some(loadavg) = loadavg() {
        host.insert("loadavg".into(), json!(loadavg));
    }
    Value::Object(host)
}

#[cfg(target_os = "linux")]
fn loadavg() -> Option<Vec<f64>> {
    let text = std::fs::read_to_string("/proc/loadavg").ok()?;
    let vals: Vec<f64> = text
        .split_whitespace()
        .take(3)
        .filter_map(|s| s.parse().ok())
        .collect();
    (vals.len() == 3).then_some(vals)
}

#[cfg(target_os = "macos")]
fn loadavg() -> Option<Vec<f64>> {
    let out = std::process::Command::new("sysctl")
        .args(["-n", "vm.loadavg"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    // "{ 1.23 4.56 7.89 }"
    let vals: Vec<f64> = text
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .filter_map(|s| s.parse().ok())
        .collect();
    (vals.len() >= 3).then(|| vals[..3].to_vec())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn loadavg() -> Option<Vec<f64>> {
    None
}

fn git_sha() -> &'static str {
    static SHA: OnceLock<String> = OnceLock::new();
    SHA.get_or_init(|| {
        std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unknown".to_string())
    })
    .as_str()
}

/// Assemble the `herdr-t3/perf-gpui` v1 document. Pure — unit tests
/// drive it with synthetic snapshots; the writer below only adds I/O.
pub fn build_report(inputs: &ReportInputs) -> Value {
    let snap = inputs.snapshot;
    let uptime_ms = snap.uptime_ms;
    let mut legs = Map::new();

    // ---- startup leg ----
    if let Some((_, ms)) = inputs
        .marks
        .iter()
        .find(|(stage, _)| stage == "view.firstFrame")
    {
        legs.insert("startup".into(), json!({ "startup_ms": ms }));
    }

    // ---- idle leg: [0, activity_at or now) ----
    let idle_end = snap.activity_at.unwrap_or(uptime_ms);
    let (samples, cpu_delta, span_ms) = window_samples(&snap.samples, 0, idle_end);
    let (frames, lt_count, lt_total, lt_max) = frame_fields(&snap.frame_intervals, 0, idle_end);
    let mut idle = Map::new();
    idle.insert("seconds".into(), json!(idle_end as f64 / 1000.0));
    idle.insert("frames".into(), frames);
    idle.insert("longtask_count".into(), json!(lt_count));
    idle.insert("longtask_total_ms".into(), json!(lt_total));
    idle.insert("longtask_max_ms".into(), json!(lt_max));
    let input_paint = latency_percentiles(
        &snap
            .input_latencies
            .iter()
            .filter(|(landed, _)| *landed <= idle_end)
            .map(|(_, lat)| *lat as f64)
            .collect::<Vec<_>>(),
    );
    if let Some(ip) = input_paint {
        idle.insert("input_paint".into(), ip);
    }
    if let Some(mem) = memory_block(&samples, None) {
        idle.insert("memory".into(), mem);
    }
    if let (Some(cpu_ms), true) = (cpu_delta, span_ms > 0) {
        let cpu_count = inputs.cpu_count.max(1) as f64;
        idle.insert(
            "cpu_utilization_pct".into(),
            json!((cpu_ms as f64 / span_ms as f64) / cpu_count * 100.0),
        );
        idle.insert("cpu_time_ms".into(), json!(cpu_ms));
    }
    legs.insert("idle".into(), Value::Object(idle));

    // ---- longrun leg: whole-run samples ----
    let rss_samples: Vec<PerfSample> = snap
        .samples
        .iter()
        .copied()
        .filter(|s| s.rss_mb.is_some())
        .collect();
    if rss_samples.len() >= 2 {
        let first_t = rss_samples.first().unwrap().t;
        let last_t = rss_samples.last().unwrap().t;
        let duration_s = (last_t - first_t) as f64 / 1000.0;
        // Probe uptime → wall clock: the probe started `uptime_ms`
        // before `now_unix_ms`, so sample.t maps to
        // now - (uptime - t).
        let probe_start_unix_ms = inputs.now_unix_ms.saturating_sub(uptime_ms);
        let sample_json: Vec<Value> = rss_samples
            .iter()
            .enumerate()
            .map(|(i, s)| {
                json!({
                    "t": iso_unix_ms(probe_start_unix_ms.saturating_add(s.t)),
                    "rss_mb": s.rss_mb.unwrap_or(0),
                    "heap_mb": s.heap_mb,
                    "cpu_pct": cpu_pct_value(&rss_samples, i),
                })
            })
            .collect();
        let peak_rss = rss_samples.iter().filter_map(|s| s.rss_mb).max().unwrap_or(0);
        let mut longrun = Map::new();
        longrun.insert("duration_s".into(), json!(duration_s));
        longrun.insert("rss_slope_mb_per_min".into(), json!(rss_slope_mb_per_min(&rss_samples).unwrap_or(0.0)));
        longrun.insert("peak_rss_mb".into(), json!(peak_rss));
        longrun.insert("sample_interval_s".into(), json!(duration_s / (rss_samples.len() - 1) as f64));
        longrun.insert("samples".into(), Value::Array(sample_json));
        if let Some(heap_slope) = heap_slope_mb_per_min(&rss_samples) {
            longrun.insert("heap_slope_mb_per_min".into(), json!(heap_slope));
        }
        if let Some(peak_heap) = rss_samples.iter().filter_map(|s| s.heap_mb).max() {
            longrun.insert("peak_heap_mb".into(), json!(peak_heap));
        }
        // Whole-run CPU utilization — same normalization as the idle
        // leg (cpu_delta / span / cpu_count).
        let (cpu_delta_all, span_all) = {
            let first = rss_samples.first().unwrap();
            let last = rss_samples.last().unwrap();
            let delta = match (first.cpu_ms, last.cpu_ms) {
                (Some(a), Some(b)) => Some(b.saturating_sub(a)),
                _ => None,
            };
            (delta, last.t.saturating_sub(first.t))
        };
        if let (Some(cpu_ms), true) = (cpu_delta_all, span_all > 0) {
            let cpu_count = inputs.cpu_count.max(1) as f64;
            longrun.insert(
                "cpu_utilization_pct".into(),
                json!((cpu_ms as f64 / span_all as f64) / cpu_count * 100.0),
            );
            longrun.insert("cpu_time_ms".into(), json!(cpu_ms));
        }
        if let Some(mem) = memory_block(&rss_samples, inputs.memory_host) {
            longrun.insert("memory".into(), mem);
        }
        legs.insert("longrun".into(), Value::Object(longrun));
    }

    // ---- workload legs: driver-bracketed windows (issue #796) ----
    // A still-open window is reported with `now` as its end edge and
    // the current cumulative counters — a kill mid-leg still yields
    // partial, honestly-bounded evidence.
    let mut windows: Vec<(PerfLeg, u64, u64, PerfCounters, PerfCounters)> = snap
        .leg_windows
        .iter()
        .map(|w| (w.leg, w.start_ms, w.end_ms, w.start.clone(), w.end.clone()))
        .collect();
    if let Some(open) = &snap.open_leg {
        windows.push((
            open.leg,
            open.start_ms,
            uptime_ms,
            open.start.clone(),
            PerfCounters {
                delivery_bytes_total: snap.delivery_bytes_total,
                attach_count: snap.attach_count,
                detach_count: snap.detach_count,
                rpc_totals: snap.rpc_totals.clone(),
            },
        ));
    }
    for (leg, ws, we, start_counters, end_counters) in &windows {
        if let Some(json) = workload_leg(
            inputs,
            snap,
            *leg,
            *ws,
            *we,
            start_counters,
            end_counters,
        ) {
            legs.insert(leg.as_str().into(), json);
        }
    }

    let mut report = Map::new();
    report.insert("format".into(), json!("herdr-t3/perf-gpui"));
    report.insert("version".into(), json!(1));
    report.insert(
        "generated_at".into(),
        json!(iso_unix_ms(inputs.now_unix_ms)),
    );
    report.insert("git_sha".into(), json!(git_sha()));
    report.insert("host".into(), host_block());
    if let Some(load) = loadavg() {
        let mut cond = Map::new();
        cond.insert("loadavg_1m".into(), json!(load[0]));
        report.insert("condition".into(), Value::Object(cond));
    }
    report.insert(
        "workload".into(),
        json!({
            "emitter": "herdr-ui perf_report",
            "scenario": inputs.scenario,
        }),
    );
    report.insert("legs".into(), Value::Object(legs));
    if let Some(mem) = memory_block(&snap.samples, inputs.memory_host) {
        report.insert("memory".into(), mem);
    }
    Value::Object(report)
}

/// Per-sample CPU% — process CPU-time delta since the previous
/// sampled point ÷ wall delta, as % of ONE core (the Electron
/// `cpu_pct` per-process analogue; machine-wide normalization lives
/// in the leg-level `cpu_utilization_pct`).
fn cpu_pct_value(samples: &[PerfSample], idx: usize) -> Option<f64> {
    if idx == 0 {
        return None;
    }
    let (prev, s) = (samples[idx - 1], samples[idx]);
    match (prev.cpu_ms, s.cpu_ms) {
        (Some(a), Some(b)) => {
            let dt_ms = s.t.saturating_sub(prev.t).max(1) as f64;
            Some((b.saturating_sub(a) as f64 / dt_ms) * 100.0)
        }
        _ => None,
    }
}

fn heap_slope_mb_per_min(samples: &[PerfSample]) -> Option<f64> {
    let pts: Vec<(f64, f64)> = samples
        .iter()
        .filter_map(|s| s.heap_mb.map(|h| (s.t as f64 / 60_000.0, h as f64)))
        .collect();
    if pts.len() < 2 {
        return None;
    }
    let n = pts.len() as f64;
    let sx: f64 = pts.iter().map(|p| p.0).sum();
    let sy: f64 = pts.iter().map(|p| p.1).sum();
    let sxx: f64 = pts.iter().map(|p| p.0 * p.0).sum();
    let sxy: f64 = pts.iter().map(|p| p.0 * p.1).sum();
    let denom = n * sxx - sx * sx;
    if denom.abs() < f64::EPSILON {
        return None;
    }
    Some((n * sxy - sx * sy) / denom)
}

/* ------------------------ workload legs (#796) ------------------------ */

/// Build one workload leg from a driver-bracketed window. Frame legs
/// (`storm`/`switch`) share the idle-leg field set filtered to
/// `[start, end]`; `switch` additionally requires `switch_latency`
/// percentiles — a window with zero resolved switches yields `None`
/// (schema requires the field, so the leg is omitted rather than
/// emitted invalid). Delivery legs (`terminal_io`/`hidden`) emit the
/// counter deltas captured at both window edges plus per-method
/// `rpc_counts` diffs.
fn workload_leg(
    inputs: &ReportInputs,
    snap: &PerfSnapshot,
    leg: PerfLeg,
    window_start: u64,
    window_end: u64,
    start_counters: &PerfCounters,
    end_counters: &PerfCounters,
) -> Option<Value> {
    let seconds = window_end.saturating_sub(window_start) as f64 / 1000.0;
    match leg {
        PerfLeg::Storm | PerfLeg::Switch => {
            let (samples, cpu_delta, span_ms) =
                window_samples(&snap.samples, window_start, window_end);
            let (frames, lt_count, lt_total, lt_max) = frame_fields(
                &snap.frame_intervals,
                window_start,
                window_end,
            );
            let mut leg_json = Map::new();
            leg_json.insert("seconds".into(), json!(seconds));
            leg_json.insert("frames".into(), frames);
            leg_json.insert("longtask_count".into(), json!(lt_count));
            leg_json.insert("longtask_total_ms".into(), json!(lt_total));
            leg_json.insert("longtask_max_ms".into(), json!(lt_max));
            let input_paint = latency_percentiles(
                &snap
                    .input_latencies
                    .iter()
                    .filter(|(landed, _)| *landed > window_start && *landed <= window_end)
                    .map(|(_, lat)| *lat as f64)
                    .collect::<Vec<_>>(),
            );
            if let Some(ip) = input_paint {
                leg_json.insert("input_paint".into(), ip);
            }
            if let Some(mem) = memory_block(&samples, None) {
                leg_json.insert("memory".into(), mem);
            }
            if let (Some(cpu_ms), true) = (cpu_delta, span_ms > 0) {
                let cpu_count = inputs.cpu_count.max(1) as f64;
                leg_json.insert(
                    "cpu_utilization_pct".into(),
                    json!((cpu_ms as f64 / span_ms as f64) / cpu_count * 100.0),
                );
                leg_json.insert("cpu_time_ms".into(), json!(cpu_ms));
            }
            if leg == PerfLeg::Switch {
                // `switch_latency` is required content of the switch
                // leg — no resolved switches means the window is not
                // evidence, so the leg is omitted entirely.
                let latencies: Vec<f64> = snap
                    .switch_latencies
                    .iter()
                    .filter(|(landed, _)| *landed > window_start && *landed <= window_end)
                    .map(|(_, lat)| *lat as f64)
                    .collect();
                leg_json.insert("switch_latency".into(), latency_percentiles(&latencies)?);
            }
            Some(Value::Object(leg_json))
        }
        PerfLeg::TerminalIo | PerfLeg::Hidden => {
            let delivery_delta = end_counters
                .delivery_bytes_total
                .saturating_sub(start_counters.delivery_bytes_total);
            let attach_delta = end_counters
                .attach_count
                .saturating_sub(start_counters.attach_count);
            let detach_delta = end_counters
                .detach_count
                .saturating_sub(start_counters.detach_count);
            let mut leg_json = Map::new();
            leg_json.insert("seconds".into(), json!(seconds));
            leg_json.insert("delivery_bytes_total".into(), json!(delivery_delta));
            leg_json.insert("attach_count".into(), json!(attach_delta));
            leg_json.insert("detach_count".into(), json!(detach_delta));
            if seconds > 0.0 {
                leg_json.insert(
                    "delivery_bytes_per_sec".into(),
                    json!(delivery_delta as f64 / seconds),
                );
            }
            // Per-method settled-RPC deltas across the window — driver
            // RPCs (pane.send_text, pane.scroll, …) appear under their
            // own method names, distinguishable from user traffic.
            let mut rpc_counts = Map::new();
            for (method, end_count) in &end_counters.rpc_totals {
                let delta = end_count.saturating_sub(
                    start_counters.rpc_totals.get(method).copied().unwrap_or(0),
                );
                if delta > 0 {
                    rpc_counts.insert(method.clone(), json!(delta));
                }
            }
            if !rpc_counts.is_empty() {
                leg_json.insert("rpc_counts".into(), Value::Object(rpc_counts));
            }
            Some(Value::Object(leg_json))
        }
    }
}

/* ------------------------------ writer -------------------------------- */

/// Write the report atomically (tmp + rename) so a kill mid-write
/// never leaves a truncated JSON at the target path.
pub fn write_report(path: &Path, report: &Value) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(report)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forensics::PerfSample;

    fn snap() -> PerfSnapshot {
        PerfSnapshot {
            uptime_ms: 10_000,
            activity_at: None,
            frame_intervals: vec![(100, 8), (200, 20), (300, 5000)],
            input_latencies: vec![(150, 12), (250, 30)],
            rpc_events: vec![(100, "pane.list".into()), (200, "pane.list".into()), (300, "worktree.list".into())],
            rpc_totals: Default::default(),
            samples: vec![
                PerfSample { t: 0, rss_mb: Some(100), heap_mb: Some(10), cpu_ms: Some(0) },
                PerfSample { t: 5_000, rss_mb: Some(120), heap_mb: Some(12), cpu_ms: Some(250) },
                PerfSample { t: 10_000, rss_mb: Some(110), heap_mb: Some(11), cpu_ms: Some(400) },
            ],
            delivery_bytes_total: 42,
            attach_count: 2,
            detach_count: 1,
            ..Default::default()
        }
    }

    fn inputs<'a>(snap: &'a PerfSnapshot, marks: &'a [(String, u128)]) -> ReportInputs<'a> {
        ReportInputs {
            snapshot: snap,
            memory_host: None,
            marks,
            now_unix_ms: 1_700_000_000_000,
            cpu_count: 8,
            scenario: "unattended",
        }
    }

    #[test]
    fn iso_unix_ms_matches_known_instants() {
        assert_eq!(iso_unix_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_unix_ms(1_700_000_000_000), "2023-11-14T22:13:20.000Z");
        assert_eq!(iso_unix_ms(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn build_report_emits_startup_idle_longrun() {
        let snap = snap();
        let marks = vec![("view.firstFrame".to_string(), 850u128)];
        let report = build_report(&inputs(&snap, &marks));
        assert_eq!(report["format"], "herdr-t3/perf-gpui");
        assert_eq!(report["version"], 1);
        assert_eq!(report["legs"]["startup"]["startup_ms"], 850);

        let idle = &report["legs"]["idle"];
        assert_eq!(idle["seconds"], 10.0);
        // intervals: (100,8),(200,20) inside window; (300,5000) dropped
        // at collection but here it's in the ring with end<=idle_end —
        // interval 5000 > gap so it would never be recorded; the ring
        // fixture keeps it to prove window filtering doesn't re-check.
        assert_eq!(idle["frames"]["count"], 3);
        // intervals >16.7 ms budget: 20 and 5000 → 2 longtasks
        assert_eq!(idle["longtask_count"], 2);
        assert_eq!(idle["longtask_max_ms"], 5000);
        assert!(idle["input_paint"]["p95"].as_f64().unwrap() > 0.0);
        assert!(idle["cpu_utilization_pct"].is_number());

        let longrun = &report["legs"]["longrun"];
        assert_eq!(longrun["samples"].as_array().unwrap().len(), 3);
        assert_eq!(longrun["peak_rss_mb"], 120);
        assert!(longrun["rss_slope_mb_per_min"].is_number());
    }

    #[test]
    fn idle_window_freezes_at_first_activity() {
        let mut snap = snap();
        snap.activity_at = Some(250);
        let marks = vec![("view.firstFrame".to_string(), 100u128)];
        let report = build_report(&inputs(&snap, &marks));
        let idle = &report["legs"]["idle"];
        assert_eq!(idle["seconds"], 0.25);
        // only intervals ending <= 250 and samples <= 250 count —
        // samples start at t=0 so none qualify except the first
        assert_eq!(idle["frames"]["count"], 2);
        assert_eq!(idle["memory"]["rss_mb"], 100);
        // longrun still sees the whole run
        assert_eq!(report["legs"]["longrun"]["samples"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn startup_leg_omitted_without_first_frame_mark() {
        let snap = snap();
        let report = build_report(&inputs(&snap, &[]));
        assert!(report["legs"].get("startup").is_none());
        assert!(report["legs"].get("idle").is_some());
    }

    #[test]
    fn longrun_omitted_with_fewer_than_two_rss_samples() {
        let mut snap = snap();
        snap.samples.truncate(1);
        let report = build_report(&inputs(&snap, &[]));
        assert!(report["legs"].get("longrun").is_none());
    }

    #[test]
    fn write_report_is_atomic_and_creates_parents() {
        let dir = std::env::temp_dir().join(format!("perf-report-test-{}", std::process::id()));
        let path = dir.join("nested").join("report.json");
        let report = json!({"format": "herdr-t3/perf-gpui"});
        write_report(&path, &report).unwrap();
        let back: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(back["format"], "herdr-t3/perf-gpui");
        assert!(!dir.join("nested").join("report.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /* ---------------- workload legs (issue #796) ---------------- */

    use crate::forensics::{LegWindow, PerfCounters, PerfLeg};

    fn counters(
        delivery: u64,
        attach: u64,
        detach: u64,
        rpc: &[(&str, u64)],
    ) -> PerfCounters {
        PerfCounters {
            delivery_bytes_total: delivery,
            attach_count: attach,
            detach_count: detach,
            rpc_totals: rpc
                .iter()
                .map(|(m, n)| (m.to_string(), *n))
                .collect(),
        }
    }

    #[test]
    fn workload_legs_emit_from_driver_windows() {
        let mut snap = snap();
        snap.uptime_ms = 20_000;
        snap.leg_windows = vec![
            LegWindow {
                leg: PerfLeg::Storm,
                start_ms: 5_000,
                end_ms: 13_500,
                start: counters(100, 1, 0, &[("pane.list", 5)]),
                end: counters(900, 1, 0, &[("pane.list", 20), ("pane.send_text", 2)]),
            },
            LegWindow {
                leg: PerfLeg::TerminalIo,
                start_ms: 14_000,
                end_ms: 19_000,
                start: counters(900, 1, 0, &[("pane.list", 20)]),
                end: counters(4_900, 4, 1, &[("pane.list", 22), ("pane.scroll", 9)]),
            },
        ];
        let report = build_report(&inputs(&snap, &[]));
        let legs = &report["legs"];

        let storm = &legs["storm"];
        assert_eq!(storm["seconds"], 8.5);
        assert!(storm["frames"]["count"].is_number());

        let tio = &legs["terminal_io"];
        assert_eq!(tio["seconds"], 5.0);
        // counter deltas across the window edges only
        assert_eq!(tio["delivery_bytes_total"], 4_000);
        assert_eq!(tio["attach_count"], 3);
        assert_eq!(tio["detach_count"], 1);
        assert_eq!(tio["rpc_counts"]["pane.scroll"], 9);
        assert_eq!(tio["rpc_counts"]["pane.list"], 2);
        // methods with no delta are absent, not zeroed
        assert!(tio["rpc_counts"].get("pane.send_text").is_none());
    }

    #[test]
    fn switch_leg_requires_resolved_switch_latencies() {
        let mut snap = snap();
        snap.uptime_ms = 20_000;
        snap.leg_windows = vec![LegWindow {
            leg: PerfLeg::Switch,
            start_ms: 1_000,
            end_ms: 7_000,
            start: counters(0, 0, 0, &[]),
            end: counters(0, 0, 0, &[]),
        }];
        // No switch landed inside the window → leg omitted (schema
        // requires switch_latency content; omit beats emit-invalid).
        let report = build_report(&inputs(&snap, &[]));
        assert!(report["legs"].get("switch").is_none());

        snap.switch_latencies = vec![(2_000, 40), (3_000, 50), (4_000, 60)];
        let report = build_report(&inputs(&snap, &[]));
        let switch = &report["legs"]["switch"];
        assert_eq!(switch["seconds"], 6.0);
        assert_eq!(switch["switch_latency"]["p50"], 50.0);
    }

    #[test]
    fn open_leg_window_reports_with_uptime_end_edge() {
        let mut snap = snap();
        snap.uptime_ms = 20_000;
        snap.open_leg = Some(crate::forensics::OpenLeg {
            leg: PerfLeg::Hidden,
            start_ms: 15_000,
            start: counters(10, 0, 0, &[]),
        });
        let report = build_report(&inputs(&snap, &[]));
        let hidden = &report["legs"]["hidden"];
        assert_eq!(hidden["seconds"], 5.0);
        assert_eq!(hidden["delivery_bytes_total"], 32); // 42 - 10
    }
}
