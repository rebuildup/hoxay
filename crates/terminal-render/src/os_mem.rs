//! Platform memory probes for the host-side watchdog sampler (issue #553).
//!
//! Mirrors `osAvailableBytes()` / `totalmem()` / the RSS half of
//! `sampleProcessMemory` in `desktop/main.ts`: Linux reads
//! `/proc/meminfo` and `/proc/self/status`, macOS shells out to the same
//! `sysctl`/`vm_stat`/`ps` tools the TS side does (spawning them on the
//! same cadence — 30 s — is parity, not a shortcut), and Windows calls
//! `GlobalMemoryStatusEx` / `K32GetProcessMemoryInfo` through `windows-sys`
//! (issue #714). Only the Windows leg needs `unsafe`; it is confined to
//! that `cfg`'d module.
//!
//! Every probe returns `Option`: a platform the host does not cover (or a
//! failed tool call) yields `None` and the host falls back to its own
//! sampler — the watchdog must never break diagnostics because a probe
//! failed, same as the TS `try/catch` around `getAppMetrics`.
//!
//! - `total_memory_bytes`: physical RAM. macOS `sysctl -n hw.memsize`,
//!   Linux `/proc/meminfo` `MemTotal`.
//! - `os_available_bytes`: bytes the OS can still give out without
//!   swapping. Linux `/proc/meminfo` `MemAvailable`; macOS `vm_stat`
//!   free+inactive+speculative+purgeable pages (Node's `os.freemem()` on
//!   macOS counts only truly-free pages and sits near 0% on a healthy
//!   machine — the false-positive the TS comment documents, so the same
//!   page-set is used here).
//! - `process_rss_bytes`: this process's resident set. Linux
//!   `/proc/self/status` `VmRSS`; macOS `ps -o rss= -p <pid>`; Windows
//!   `K32GetProcessMemoryInfo` `WorkingSetSize`.
//!
//! Platforms outside linux/macos/windows return `None` for all three;
//! the GPUI host injects its own sampler there (the contract is the
//! `Option`, not the mechanism).

// Only the macOS probes shell out; other platforms use std/fs or Win32.
#[cfg(target_os = "macos")]
use std::process::Command;

/// Physical RAM in bytes, best-effort per platform.
pub fn total_memory_bytes() -> Option<u64> {
    platform::total_memory_bytes()
}

/// OS-available memory in bytes (see module docs for the per-platform
/// definition), best-effort.
pub fn os_available_bytes() -> Option<u64> {
    platform::os_available_bytes()
}

/// This process's RSS in bytes, best-effort.
pub fn process_rss_bytes() -> Option<u64> {
    platform::process_rss_bytes()
}

/// This process's cumulative CPU time (user + system) in milliseconds,
/// best-effort — the `cpuDeltaSec` source for perf-utilization math
/// (issue #791). Linux `/proc/self/schedstat` first field (ns on-CPU);
/// macOS `ps -o time=`; Windows `GetProcessTimes` kernel+user.
pub fn process_cpu_time_ms() -> Option<u64> {
    platform::process_cpu_time_ms()
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::fs;

    fn meminfo_kb(key: &str) -> Option<u64> {
        let text = fs::read_to_string("/proc/meminfo").ok()?;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix(key) {
                // "MemTotal:       32768 kB"
                let kb: u64 = rest
                    .trim_start_matches(':')
                    .split_whitespace()
                    .next()?
                    .parse()
                    .ok()?;
                return Some(kb * 1024);
            }
        }
        None
    }

    pub fn total_memory_bytes() -> Option<u64> {
        meminfo_kb("MemTotal:")
    }

    pub fn os_available_bytes() -> Option<u64> {
        meminfo_kb("MemAvailable:")
    }

    /// `VmRSS` from `/proc/self/status`; `statm` is the fallback (second
    /// field is resident pages).
    pub fn process_rss_bytes() -> Option<u64> {
        if let Ok(status) = fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:") {
                    if let Ok(kb) = rest
                        .trim_start_matches(':')
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .parse::<u64>()
                    {
                        return Some(kb * 1024);
                    }
                }
            }
        }
        let statm = fs::read_to_string("/proc/self/statm").ok()?;
        let resident_pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
        // statm counts in pages; every Linux ABI we ship uses 4 KiB pages
        // (the `VmRSS` path above is preferred and needs no page size).
        Some(resident_pages * 4096)
    }

    /// `/proc/self/schedstat` field 1 — nanoseconds spent on-CPU
    /// (utime+stime summed by the scheduler, no CLK_TCK lookup needed).
    pub fn process_cpu_time_ms() -> Option<u64> {
        let stat = fs::read_to_string("/proc/self/schedstat").ok()?;
        let ns: u64 = stat.split_whitespace().next()?.parse().ok()?;
        Some(ns / 1_000_000)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    fn command_output(cmd: &str, args: &[&str]) -> Option<String> {
        let out = Command::new(cmd).args(args).output().ok()?;
        if !out.status.success() {
            return None;
        }
        String::from_utf8(out.stdout).ok()
    }

    pub fn total_memory_bytes() -> Option<u64> {
        command_output("sysctl", &["-n", "hw.memsize"])?
            .trim()
            .parse::<u64>()
            .ok()
    }

    /// `vm_stat` page counters, summed over the same four page classes
    /// the TS `osAvailableBytes` uses: free + inactive + speculative +
    /// purgeable. Page size comes from the header line; the historical
    /// 16 KiB default covers headers that omit it.
    pub fn os_available_bytes() -> Option<u64> {
        let out = command_output("vm_stat", &[])?;
        let mut page_size: u64 = 16 * 1024;
        for line in out.lines() {
            if let Some(rest) = line.trim().strip_prefix("page size of") {
                // "page size of 16384 bytes"
                if let Some(n) = rest.split_whitespace().next() {
                    if let Ok(v) = n.parse::<u64>() {
                        page_size = v;
                    }
                }
                break;
            }
        }
        let pages = |name: &str| -> u64 {
            out.lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    if key.trim() != name {
                        return None;
                    }
                    // "Pages free:    12345." — strip the trailing period
                    // and any grouping separators before parsing.
                    let digits: String = value
                        .trim()
                        .trim_end_matches('.')
                        .chars()
                        .filter(|c| c.is_ascii_digit())
                        .collect();
                    digits.parse().ok()
                })
                .unwrap_or(0)
        };
        let available_pages = pages("Pages free")
            + pages("Pages inactive")
            + pages("Pages speculative")
            + pages("Pages purgeable");
        Some(available_pages * page_size)
    }

    /// `ps -o rss=` reports resident set in KiB for this pid.
    pub fn process_rss_bytes() -> Option<u64> {
        let pid = std::process::id().to_string();
        let kb: u64 = command_output("ps", &["-o", "rss=", "-p", pid.as_str()])?
            .trim()
            .parse()
            .ok()?;
        Some(kb * 1024)
    }

    /// `ps -o time=` reports cumulative CPU as `[[dd-]hh:]mm:ss[.cc]`.
    pub fn process_cpu_time_ms() -> Option<u64> {
        let pid = std::process::id().to_string();
        parse_ps_cputime(&command_output("ps", &["-o", "time=", "-p", pid.as_str()])?)
    }

    /// `[[dd-]hh:]mm:ss[.cc]` → milliseconds. Split on ':' so the
    /// optional day/hour prefixes fall out naturally; the seconds
    /// field may carry a fractional part.
    pub(crate) fn parse_ps_cputime(text: &str) -> Option<u64> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let mut parts = text.split(':').rev();
        let secs: f64 = parts.next()?.trim().parse().ok()?;
        let mut ms = (secs * 1000.0) as u64;
        let mut unit_ms = 60_000u64;
        for part in parts {
            // A day prefix arrives as `dd-` glued to the hour field.
            let parsed = part.trim().split_once('-').map_or_else(
                || part.trim().parse::<u64>().ok().map(|h| (0, h)),
                |(d, h)| match (d.trim().parse::<u64>(), h.trim().parse::<u64>()) {
                    (Ok(d), Ok(h)) => Some((d, h)),
                    _ => None,
                },
            )?;
            let (days, hours) = parsed;
            ms += hours * unit_ms;
            if days > 0 {
                ms += days * 86_400_000;
            }
            unit_ms = unit_ms.saturating_mul(60);
        }
        Some(ms)
    }
}

#[cfg(target_os = "windows")]
mod platform {
    //! Windows probes via `windows-sys` (issue #714) — the same Win32
    //! quantities the other platforms report:
    //! - total/available physical memory: `GlobalMemoryStatusEx`
    //!   (`ullTotalPhys` / `ullAvailPhys`, kernel32.dll — present since
    //!   Windows XP, so no version gate).
    //! - process RSS: `K32GetProcessMemoryInfo` `WorkingSetSize` — the
    //!   kernel32 export of the psapi counter, so no psapi.dll link is
    //!   needed and the pseudo-handle from `GetCurrentProcess` applies
    //!   to this process only.

    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    fn memory_status_ex() -> Option<MEMORYSTATUSEX> {
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: `status` is a live, correctly-sized MEMORYSTATUSEX and
        // `dwLength` is set before the call, as the API requires.
        if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
            return None;
        }
        Some(status)
    }

    pub fn total_memory_bytes() -> Option<u64> {
        memory_status_ex().map(|s| s.ullTotalPhys)
    }

    /// `ullAvailPhys` — physical memory immediately available to
    /// allocating processes without paging. This is the Windows
    /// equivalent of the Linux `MemAvailable` / macOS page-set probes.
    pub fn os_available_bytes() -> Option<u64> {
        memory_status_ex().map(|s| s.ullAvailPhys)
    }

    /// `WorkingSetSize` — resident physical pages of this process, the
    /// RSS analogue the watchdog slope math consumes.
    pub fn process_rss_bytes() -> Option<u64> {
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        // SAFETY: `GetCurrentProcess` returns a pseudo-handle (-1) valid
        // for the calling process only; `counters` is a live, correctly
        // sized/initialized PROCESS_MEMORY_COUNTERS.
        if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) } == 0
        {
            return None;
        }
        Some(counters.WorkingSetSize as u64)
    }

    /// `GetProcessTimes` kernel+user FILETIMEs — cumulative on-CPU
    /// time for this process (100 ns units → ms).
    pub fn process_cpu_time_ms() -> Option<u64> {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::GetProcessTimes;

        let mut created = FILETIME::default();
        let mut exited = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        // SAFETY: `GetCurrentProcess` returns a pseudo-handle (-1) valid
        // for the calling process only; all four out-params are live,
        // correctly-sized FILETIMEs.
        if unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        } == 0
        {
            return None;
        }
        let ticks = |ft: FILETIME| ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
        Some((ticks(kernel) + ticks(user)) / 10_000)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod platform {
    //! No probe exists for other platforms (BSDs differ per flavour).
    //! Hosts inject a sampler.
    pub fn total_memory_bytes() -> Option<u64> {
        None
    }
    pub fn os_available_bytes() -> Option<u64> {
        None
    }
    pub fn process_rss_bytes() -> Option<u64> {
        None
    }
    pub fn process_cpu_time_ms() -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_return_something_or_none_never_panic() {
        // Platform-dependent: on linux/macos these must return Some with
        // sane values; elsewhere None is the contract.
        if let Some(total) = total_memory_bytes() {
            assert!(
                total >= 512 * 1024 * 1024,
                "RAM below 512 MiB is implausible"
            );
        }
        if let Some(avail) = os_available_bytes() {
            assert!(avail <= total_memory_bytes().unwrap_or(u64::MAX));
        }
        if let Some(rss) = process_rss_bytes() {
            assert!(rss > 0);
            assert!(rss < total_memory_bytes().unwrap_or(u64::MAX));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn vm_stat_parser_handles_real_output_shape() {
        // The parser is exercised against the live `vm_stat` on macOS;
        // assert the page-size header and the four counters were found
        // (available > 0 on any non-exhausted machine).
        let avail = os_available_bytes().expect("vm_stat must work on macOS");
        assert!(avail > 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn ps_cputime_parses_ps_shapes() {
        use super::platform::parse_ps_cputime;
        assert_eq!(parse_ps_cputime("  0:00.01\n"), Some(10));
        assert_eq!(parse_ps_cputime("12:34.56"), Some(754_560));
        assert_eq!(parse_ps_cputime("1:02:03"), Some(3_723_000));
        assert_eq!(parse_ps_cputime("2-03:04:05"), Some(183_845_000));
        assert_eq!(parse_ps_cputime(""), None);
        assert_eq!(parse_ps_cputime("bogus"), None);
    }
}
