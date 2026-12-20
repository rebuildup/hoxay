//! Build-time identity stamping for the CPUI product host (issue #1182).
//!
//! Emits `HOXAY_COMMIT` / `HOXAY_VERSION` cargo env vars so the running
//! binary can report its real build identity instead of a placeholder:
//!
//! - commit: `HOXAY_COMMIT` or `HERDR_T3_COMMIT` env wins (packagers can
//!   stamp like the Electron bundle's `--define`), else `git rev-parse
//!   HEAD` from the workspace checkout, else `"unknown"`.
//! - version: `HOXAY_VERSION` env wins, else the workspace
//!   `package.json` `version` field (same source the Electron plist and
//!   bundle report), else the crate version.
//! - tag: `HOXAY_BUILD_TAG`/`HERDR_T3_BUILD_TAG` env wins (packagers can
//!   stamp the release tag explicitly), else `git describe --tags
//!   --exact-match HEAD` — the tag only when HEAD *is* a tag commit —
//!   else `""`. A non-tag build carries no tag so the display falls
//!   back to `version (short-commit)` (issue #1614).
//!
//! Read-only metadata only — no secrets, no paths beyond the manifest
//! dir, and a missing git checkout degrades to `"unknown"`, never a
//! build failure.

use std::env;

// Watch-path resolution shared with the lib's unit tests (issue #1526);
// its imports (`Path`, `PathBuf`, `Command`) serve this file too.
include!("build_stamp.rs");

fn non_empty(var: &str) -> Option<String> {
    env::var(var).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn git_head(manifest_dir: &Path) -> String {
    Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(manifest_dir)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

/// `git describe --tags --exact-match HEAD` — the tag name only when
/// HEAD is exactly a tag commit, else `""`. `--tags` includes
/// lightweight tags; annotated tags resolve to their tag name.
fn git_exact_tag(manifest_dir: &Path) -> String {
    Command::new("git")
        .args(["describe", "--tags", "--exact-match", "HEAD"])
        .current_dir(manifest_dir)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_default()
}

/// First `"version": "x.y.z"` pair in package.json text — the
/// top-level field precedes every nested one in this repo's manifest.
fn package_json_version(manifest_dir: &Path) -> Option<String> {
    let pkg = manifest_dir
        .parent()?
        .parent()?
        .join("package.json");
    let text = std::fs::read_to_string(pkg).ok()?;
    let key = text.find("\"version\"")?;
    let rest = &text[key + "\"version\"".len()..];
    let colon = rest.find(':')?;
    let rest = &rest[colon + 1..];
    let quote = rest.find('"')?;
    let rest = &rest[quote + 1..];
    let end = rest.find('"')?;
    let v = rest[..end].trim().to_string();
    if v.is_empty() { None } else { Some(v) }
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());

    let commit = non_empty("HOXAY_COMMIT")
        .or_else(|| non_empty("HERDR_T3_COMMIT"))
        .unwrap_or_else(|| git_head(&manifest_dir));
    println!("cargo:rustc-env=HOXAY_COMMIT={commit}");

    let version = non_empty("HOXAY_VERSION")
        .or_else(|| package_json_version(&manifest_dir))
        .unwrap_or_else(|| env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "unknown".into()));
    println!("cargo:rustc-env=HOXAY_VERSION={version}");

    let tag = non_empty("HOXAY_BUILD_TAG")
        .or_else(|| non_empty("HERDR_T3_BUILD_TAG"))
        .unwrap_or_else(|| git_exact_tag(&manifest_dir));
    println!("cargo:rustc-env=HOXAY_BUILD_TAG={tag}");

    println!("cargo:rerun-if-env-changed=HOXAY_COMMIT");
    println!("cargo:rerun-if-env-changed=HERDR_T3_COMMIT");
    println!("cargo:rerun-if-env-changed=HOXAY_VERSION");
    println!("cargo:rerun-if-env-changed=HOXAY_BUILD_TAG");
    println!("cargo:rerun-if-env-changed=HERDR_T3_BUILD_TAG");
    println!("cargo:rerun-if-changed=../../package.json");
    // HEAD moves must re-stamp the commit or `--version` reports whatever
    // HEAD was at the last compile (issue #1526).
    for path in watch_paths(&manifest_dir) {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}
