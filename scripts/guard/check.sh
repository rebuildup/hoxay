#!/usr/bin/env bash
# check.sh — run the guard rules contract against the whole tracked tree.
#
# This is the CI-side counterpart of the local `guard` pre-commit hook
# (issue #1146): it enforces the same common rule catalog adopted from
# rebuildup/aude-skills plus the personal rules from rebuildup/dotfiles,
# pinned to immutable refs, and evaluates every tracked file (`--all`)
# on the checked-out merge candidate. `.guard/baseline.json` grandfathers
# only the findings recorded there; anything else fails closed.
#
# Env overrides:
#   GUARD_BIN               use this guard binary instead of downloading
#   GUARD_CACHE_DIR         rules/binary cache root (default: .guard-cache)
#   GUARD_ASKILLS_REF       aude-skills ref for the common catalog
#   GUARD_DOTFILES_REF      dotfiles ref for the personal catalog
set -euo pipefail

REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

GUARD_VERSION="v0.1.1"
GUARD_ASKILLS_REF="${GUARD_ASKILLS_REF:-v0.16.0}"
GUARD_DOTFILES_REF="${GUARD_DOTFILES_REF:-edd7e3f4fc804c07fee2f3f5e466958c140b2703}"
CACHE_DIR="${GUARD_CACHE_DIR:-$REPO_ROOT/.guard-cache}"

die() { echo "guard-check: $*" >&2; exit 1; }

# --- guard binary ---------------------------------------------------------
guard_bin="${GUARD_BIN:-}"
if [ -z "$guard_bin" ]; then
  os="$(uname -s | tr '[:upper:]' '[:lower:]')"
  arch="$(uname -m)"
  case "$os-$arch" in
    darwin-arm64|darwin-aarch64)   target="aarch64-apple-darwin" ;;
    darwin-x86_64)                 target="x86_64-apple-darwin" ;;
    linux-x86_64|linux-amd64)      target="x86_64-unknown-linux-gnu" ;;
    linux-aarch64|linux-arm64)     target="aarch64-unknown-linux-gnu" ;;
    *) die "unsupported platform $os-$arch" ;;
  esac
  asset="guard-${GUARD_VERSION#v}-${target}.tar.gz"
  base="https://github.com/rebuildup/guard/releases/download/${GUARD_VERSION}"
  bin_dir="$CACHE_DIR/bin/${GUARD_VERSION}-${target}"
  guard_bin="$bin_dir/guard"
  if [ ! -x "$guard_bin" ]; then
    mkdir -p "$bin_dir"
    tmp="$(mktemp -d)"
    curl -fsSL "$base/$asset" -o "$tmp/$asset"
    curl -fsSL "$base/$asset.sha256" -o "$tmp/$asset.sha256"
    (cd "$tmp" && shasum -a 256 -c "$asset.sha256" >/dev/null 2>&1 || sha256sum -c "$asset.sha256" >/dev/null)
    tar -xzf "$tmp/$asset" -C "$bin_dir"
    # Release tarballs nest the binary under <asset-name>/.
    nested="$(find "$bin_dir" -type f -name guard | head -1)"
    [ -n "$nested" ] || die "guard binary missing in $asset"
    chmod +x "$nested"
    ln -sf "$nested" "$guard_bin"
    rm -rf "$tmp"
  fi
fi
[ -x "$guard_bin" ] || die "guard binary not executable: $guard_bin"

# --- pinned rule catalogs -------------------------------------------------
# Layout mirrors the local adoption: a generation dir containing rules/,
# so rule ids stay `rules/<group>/<name>` and .guard/baseline.json matches.
common_gen="$CACHE_DIR/common/${GUARD_ASKILLS_REF}"
if [ ! -f "$common_gen/rules/code/identifier-case-ts.json" ]; then
  tmp="$(mktemp -d)"
  git clone --quiet --depth 1 --branch "$GUARD_ASKILLS_REF" \
    https://github.com/rebuildup/aude-skills.git "$tmp/src"
  mkdir -p "$common_gen"
  cp -R "$tmp/src/rules" "$common_gen/rules"
  rm -rf "$tmp"
fi
[ -f "$common_gen/rules/code/identifier-case-ts.json" ] \
  || die "common rules catalog incomplete at $common_gen"

personal_rules="$CACHE_DIR/personal/${GUARD_DOTFILES_REF}"
if [ ! -f "$personal_rules/personal/structure/file-limit.json" ]; then
  tmp="$(mktemp -d)"
  git clone --quiet --depth 1 "https://github.com/rebuildup/dotfiles.git" "$tmp/src"
  rm -rf "$personal_rules"
  mkdir -p "$(dirname "$personal_rules")"
  cp -R "$tmp/src/rules" "$personal_rules"
  rm -rf "$tmp"
fi
[ -f "$personal_rules/personal/structure/file-limit.json" ] \
  || die "personal rules catalog incomplete at $personal_rules"

# --- effective config -----------------------------------------------------
config_dir="$CACHE_DIR/config"
mkdir -p "$config_dir"
cat > "$config_dir/config.json" <<JSON
{
  "rules": [
    "$common_gen",
    "$personal_rules"
  ],
  "required": [
    { "path": "$common_gen", "min_rules": 19 }
  ]
}
JSON

# --- check ----------------------------------------------------------------
echo "guard-check: binary=$guard_bin common=$GUARD_ASKILLS_REF personal=$GUARD_DOTFILES_REF"
GUARD_CONFIG_DIR="$config_dir" "$guard_bin" check --all --root "$REPO_ROOT"
