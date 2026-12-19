// Build-stamp watch paths for `build.rs` (issue #1526).
//
// `HOXAY_COMMIT` comes from `git rev-parse HEAD`, but cargo only re-runs
// a build script when a declared `rerun-if-changed` path moves. Without
// a watch on git metadata the stamp stays frozen at whatever HEAD was
// when the crate last compiled — a checkout or commit leaves
// `--version` reporting a stale commit. This module resolves the paths
// that move whenever HEAD does; `build.rs` includes it and `lib.rs`
// compiles it under `cfg(test)` so the resolution stays covered.

use std::path::{Path, PathBuf};
use std::process::Command;

/// `git rev-parse --git-path <name>` resolved to an absolute path.
/// `--git-path` accounts for linked worktrees (`.git` file + per-worktree
/// gitdir) where a naive `.git/<name>` join would miss.
fn git_path(manifest_dir: &Path, name: &str) -> Option<PathBuf> {
    let out = Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-path", name])
        .current_dir(manifest_dir)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    match out {
        Some(path) => Some(PathBuf::from(path)),
        // Older git without --path-format: --git-path may print a path
        // relative to the cwd (the manifest dir).
        None => Command::new("git")
            .args(["rev-parse", "--git-path", name])
            .current_dir(manifest_dir)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(|s| {
                let path = PathBuf::from(s);
                if path.is_absolute() {
                    path
                } else {
                    manifest_dir.join(path)
                }
            }),
    }
}

/// Existing files whose mtime changes whenever `HEAD` moves:
///
/// - `HEAD` itself — branch switches and checkouts rewrite it.
/// - `logs/HEAD` — the HEAD reflog records every commit, checkout,
///   reset, merge and pull on the current branch (per-worktree for
///   linked worktrees via `--git-path`).
/// - the checked-out loose ref (`refs/heads/<branch>`) when it exists —
///   extra coverage for checkouts with `core.logAllRefUpdates=false`.
///
/// Only existing paths are returned: cargo treats a missing watched
/// file as permanently dirty, which would re-run the build script (and
/// rebuild the crate) on every build.
pub fn watch_paths(manifest_dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = ["HEAD", "logs/HEAD"]
        .iter()
        .filter_map(|name| git_path(manifest_dir, name))
        .filter(|path| path.exists())
        .collect();
    if let Some(head) = git_path(manifest_dir, "HEAD")
        .and_then(|path| std::fs::read_to_string(path).ok())
    {
        if let Some(reference) = head.trim().strip_prefix("ref:") {
            let reference = reference.trim();
            if let Some(path) = git_path(manifest_dir, reference) {
                if path.exists() && !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The crate manifest dir sits inside the repo checkout, so git
    /// resolution works in CI and in linked worktrees alike.
    fn manifest_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    #[test]
    fn watch_paths_resolve_inside_the_checkout() {
        let paths = watch_paths(&manifest_dir());
        assert!(
            paths.iter().any(|p| p.ends_with("HEAD")),
            "expected a HEAD watch path, got {paths:?}"
        );
        for path in &paths {
            assert!(path.exists(), "watched path missing: {}", path.display());
            assert!(path.is_absolute(), "watched path not absolute: {}", path.display());
        }
    }

    #[test]
    fn build_rs_declares_the_watch() {
        // Guard the wiring, not just the helper: build.rs must emit the
        // resolved paths as rerun-if-changed or the stamp still goes stale.
        let build_rs = std::fs::read_to_string(manifest_dir().join("build.rs")).unwrap();
        assert!(
            build_rs.contains("watch_paths") && build_rs.contains("rerun-if-changed"),
            "build.rs must emit watch_paths() via cargo:rerun-if-changed"
        );
    }
}
