//! Links the native libghostty-vt built by scripts/ghostty-vt/build-native.sh
//! into <repo>/native/. The artifact is gitignored; CI builds it before
//! compiling this crate (see scripts/ci.sh).
//!
//! Windows (issue #744): zig emits a COFF archive `ghostty-vt.lib` —
//! MSVC's linker resolves `static=ghostty-vt` to that name, so only the
//! searched file differs.

use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let native = manifest.join("../../native");
    // Link search dir holds ONLY the static archive: with the dylib beside it
    // ld64 prefers the dylib and the test/binary then needs an rpath.
    #[cfg(target_os = "windows")]
    let lib = native.join("static/ghostty-vt.lib");
    #[cfg(not(target_os = "windows"))]
    let lib = native.join("static/libghostty-vt.a");
    // The archive is gitignored, so guard's materialized-index clippy run
    // never sees it. Emit the directives unconditionally and warn instead of
    // asserting: `cargo check`/`clippy` never links, while a real build still
    // fails at link time with the path printed here.
    if !lib.exists() {
        println!(
            "cargo:warning=native libghostty-vt missing ({}): run scripts/ghostty-vt/build-native.sh first",
            lib.display()
        );
    }
    println!("cargo:rustc-link-search=native={}", native.join("static").display());
    println!("cargo:rustc-link-lib=static=ghostty-vt");
    println!("cargo:rerun-if-changed={}", lib.display());
}
