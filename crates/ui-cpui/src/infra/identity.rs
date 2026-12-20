//! Runtime build/provider identity for the CPUI product host
//! (issue #1182).
//!
//! The user could not tell which backend a running `hoxay` actually is
//! (CPUI vs GPUI vs Electron) or which build it carries. This module is
//! the single canonical identity record:
//!
//! - `host` — the host family declared by the entry-point binary at
//!   startup (`hoxay-cpui` declares `cpui`), falling back to the
//!   running executable's file stem for lib consumers that never set
//!   it. The packaged `.app` executable is named `hoxay` for every
//!   flavor, so the exe name alone cannot distinguish backends — the
//!   bin's declaration is the execution-path truth.
//! - `version`/`commit` — stamped at build time by `build.rs`
//!   (`HOXAY_VERSION` from the workspace `package.json`, `HOXAY_COMMIT`
//!   from env or `git rev-parse HEAD`; `"unknown"` when neither exists).
//! - `providers` — the runtime composition this binary actually ships:
//!   the CPUI shell, the libghostty-vt terminal core and the
//!   herdr-bridge session channel. Feature-level provider routing
//!   (Electron fallback surfaces etc.) is recorded as gaps, not
//!   guessed.
//!
//! Consumers: the `hoxay-cpui` startup log record, the `--version` /
//! `--diagnose` read-only CLI, and the forensics `dump_json` app block
//! — one identity everywhere, no secrets or terminal content.

use serde_json::{json, Value};
use std::path::Path;
use std::sync::OnceLock;

static HOST: OnceLock<String> = OnceLock::new();

/// Host family name the shipping CPUI product binary declares.
pub const PRODUCT_HOST: &str = "cpui";

/// Declare the host family for this process — called once by the
/// entry-point binary (`hoxay-cpui` → `"cpui"`). First call wins;
/// later calls are ignored so a nested component cannot relabel the
/// product.
pub fn set_host(name: &str) {
    let _ = HOST.set(name.to_string());
}

/// Executable file stem — fallback host identity when no binary
/// declared one (tests, story runner, lib consumers).
pub fn exe_host() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| host_for_exe(&p))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

/// Host identity for an explicit exe path — testable seam.
pub fn host_for_exe(path: &Path) -> Option<String> {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
}

/// Effective host: the declared family, else the exe stem, else
/// `"unknown"`.
pub fn host() -> String {
    HOST
        .get()
        .cloned()
        .unwrap_or_else(exe_host)
}

/// Build version stamped by `build.rs` (`HOXAY_VERSION`).
fn build_version() -> &'static str {
    option_env!("HOXAY_VERSION").unwrap_or("unknown")
}

/// Build commit stamped by `build.rs` (`HOXAY_COMMIT`, full SHA).
fn build_commit() -> &'static str {
    option_env!("HOXAY_COMMIT").unwrap_or("unknown")
}

/// Release tag stamped by `build.rs` (`HOXAY_BUILD_TAG`) — non-empty
/// only when HEAD is exactly a tag commit (issue #1614). Untagged
/// builds carry `""` so the display falls back to `version (sha)`.
fn build_tag() -> &'static str {
    option_env!("HOXAY_BUILD_TAG").unwrap_or("")
}

/// User-facing version string (issue #1614): a tag-exact build shows
/// the tag (`v0.10.1`); any other build shows `version (short-sha)`
/// so staged/untagged installs are distinguishable at a glance.
pub fn display_version() -> String {
    display_version_for(build_version(), build_commit(), build_tag())
}

/// Display rule as a pure function — testable without rebuilds.
fn display_version_for(version: &str, commit: &str, tag: &str) -> String {
    if !tag.is_empty() {
        return tag.to_string();
    }
    let short: String = commit.chars().take(8).collect();
    if short.is_empty() || short == "unknown" {
        return version.to_string();
    }
    format!("{version} ({short})")
}

/// The provider map for this binary — structural composition only.
/// `ui` is the CPUI shell host family this crate builds; `terminal` is
/// the vendored libghostty-vt cell-grid core; `bridge` is the
/// herdr-bridge session channel the product attaches through. Anything
/// not listed is not provided by this binary (Electron/GPUI fallbacks
/// live in their own hosts).
fn providers() -> Value {
    json!({
        "ui": "cpui",
        "terminal": "ghostty-vt",
        "bridge": "herdr-bridge",
    })
}

/// Canonical identity JSON for an explicit host name.
pub fn as_json(host: &str) -> Value {
    json!({
        "host": host,
        "version": build_version(),
        "commit": build_commit(),
        "tag": build_tag(),
        "display": display_version(),
        "providers": providers(),
    })
}

/// Identity of the currently running host (declared or exe-derived).
pub fn current() -> Value {
    as_json(&host())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_has_required_fields() {
        let v = as_json("cpui");
        assert_eq!(v["host"], "cpui");
        assert!(v["version"].is_string());
        assert!(v["commit"].is_string());
        assert_eq!(v["providers"]["ui"], "cpui");
        assert_eq!(v["providers"]["terminal"], "ghostty-vt");
        assert_eq!(v["providers"]["bridge"], "herdr-bridge");
    }

    #[test]
    fn display_version_prefers_tag_then_sha() {
        assert_eq!(display_version_for("0.10.1", "abc123", "v0.10.1"), "v0.10.1");
        assert_eq!(
            display_version_for("0.10.1", "0123456789abcdef", ""),
            "0.10.1 (01234567)"
        );
        assert_eq!(display_version_for("0.10.1", "unknown", ""), "0.10.1");
    }

    #[test]
    fn host_for_exe_reads_file_stem() {
        assert_eq!(
            host_for_exe(Path::new("/x/hoxay-cpui")).as_deref(),
            Some("hoxay-cpui")
        );
        assert_eq!(
            host_for_exe(Path::new("ui-story-runner")).as_deref(),
            Some("ui-story-runner")
        );
    }
}
