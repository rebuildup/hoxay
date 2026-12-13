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
//!
//! Reads workspace metadata. A missing git checkout degrades to
//! `"unknown"` without failing the build.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn non_empty(var: &str) -> Option<String> {
    env::var(var).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn git_value(manifest_dir: &Path, args: &[&str]) -> Option<String> {
    Command::new("git")
        .args(args)
        .current_dir(manifest_dir)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn watch_git_path(manifest_dir: &Path, name: &str) {
    if let Some(path) = git_value(manifest_dir, &["rev-parse", "--git-path", name]) {
        println!("cargo:rerun-if-changed={}", manifest_dir.join(path).display());
    }
}

fn git_head(manifest_dir: &Path) -> String {
    let Some(head) = git_value(manifest_dir, &["rev-parse", "HEAD"]) else {
        return "unknown".to_string();
    };
    watch_git_path(manifest_dir, "HEAD");
    if let Some(reference) = git_value(manifest_dir, &["symbolic-ref", "--quiet", "HEAD"]) {
        // Watch the loose ref even when the branch is packed. The next
        // commit can write a loose ref without touching packed-refs or HEAD.
        watch_git_path(manifest_dir, &reference);
    }
    head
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

    println!("cargo:rerun-if-env-changed=HOXAY_COMMIT");
    println!("cargo:rerun-if-env-changed=HERDR_T3_COMMIT");
    println!("cargo:rerun-if-env-changed=HOXAY_VERSION");
    println!("cargo:rerun-if-changed=../../package.json");
}
