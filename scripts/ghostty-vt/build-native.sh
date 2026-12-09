#!/usr/bin/env bash
# Rebuilds the native libghostty-vt used by crates/terminal-core (issue #286).
# Same pinned ghostty commit and zig version as build.sh (the wasm artifact);
# the kitty-on-wasm.patch is wasm-only — native builds already enable Kitty
# graphics upstream.
#
#   ZIG=/path/to/zig scripts/ghostty-vt/build-native.sh
#
# Output: native/libghostty-vt.{a,dylib,so} under the repo root (gitignored)
# plus native/BUILD_INFO.txt recording commit + zig version + target.
# The artifact embeds host-CPU instructions (no -Dtarget override), so it is
# only valid on the machine/CPU that built it — CI caches it under a
# CPU-fingerprinted key (issue #296).
set -euo pipefail
GHOSTTY_COMMIT=e95bed63330cc921f3cf2fe3d14e024396b09d43
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
zig="${ZIG:-zig}"
out="$repo/native"
mkdir -p "$out"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
# zig's package fetch (translate_c pulls arocc from codeberg) and the
# ghostty fetch itself occasionally die with transient git ProtocolError
# on CI runners (issue #918). Retry both; a persistent failure still
# fails the build — retries never mask a real error.
attempts="${HOXAY_NATIVE_BUILD_ATTEMPTS:-3}"
for attempt in $(seq 1 "$attempts"); do
  ok=1
  if [ ! -d "$work/ghostty/.git" ]; then
    if ! git -C "$work" init -q ghostty \
      || ! git -C "$work/ghostty" fetch -q --depth 1 https://github.com/ghostty-org/ghostty "$GHOSTTY_COMMIT" \
      || ! git -C "$work/ghostty" checkout -q FETCH_HEAD; then
      ok=0
    fi
  fi
  if [ "$ok" -eq 1 ] && ! (cd "$work/ghostty" && "$zig" build -Demit-lib-vt -Doptimize=ReleaseFast --prefix "$work/out"); then
    ok=0
  fi
  [ "$ok" -eq 1 ] && break
  if [ "$attempt" -lt "$attempts" ]; then
    echo "build-native: attempt $attempt/$attempts failed (transient fetch/build error?); retrying in $((attempt * 15))s" >&2
    sleep $((attempt * 15))
    rm -rf "$work/ghostty" "$work/out"
  fi
done
[ "$ok" -eq 1 ] || { echo "error: native build failed after $attempts attempts" >&2; exit 1; }
# libghostty-vt lands as libghostty-vt.{a,dylib,so} under bin/ or lib/
# (Windows: ghostty-vt.lib — no lib prefix, COFF archive).
find "$work/out" -name "*ghostty-vt*" -type f -exec cp {} "$out/" \;
# crates/terminal-core links the archive alone (see its build.rs)
mkdir -p "$out/static"
case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*)
    static_src=""
    for cand in "$out/ghostty-vt.lib" "$out/libghostty-vt.lib" "$out/libghostty-vt.a"; do
      [ -f "$cand" ] && static_src="$cand" && break
    done
    [ -n "$static_src" ] || { echo "error: no ghostty-vt static library under $out" >&2; exit 1; }
    cp "$static_src" "$out/static/ghostty-vt.lib"
    ;;
  *)
    cp "$out/libghostty-vt.a" "$out/static/libghostty-vt.a"
    ;;
esac
{
  echo "ghostty_commit=$GHOSTTY_COMMIT"
  echo "zig_version=$("$zig" version)"
  echo "target=$(uname -s)-$(uname -m)"
  echo "built_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
} > "$out/BUILD_INFO.txt"
ls -la "$out"
