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
#   GUARD_BASELINE_BASE     ref/sha the baseline-additions gate compares
#                           against (default: PR base branch, else HEAD^)
set -euo pipefail

REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

GUARD_VERSION="v0.3.0"
GUARD_ASKILLS_REF="${GUARD_ASKILLS_REF:-v0.21.0}"
GUARD_DOTFILES_REF="${GUARD_DOTFILES_REF:-738b31c7894270b551c530f6b8855957f9643a8f}"
CACHE_DIR="${GUARD_CACHE_DIR:-$REPO_ROOT/.guard-cache}"

die() { echo "guard-check: $*" >&2; exit 1; }

# --- baseline additions gate (issue #1232) ---------------------------------
# `.guard/baseline.json` grandfathers external findings; #1080 banned new
# exemptions, but `guard check` trusts whatever the file contains, so
# baseline growth was self-authorizing (e94b95bd, aa4178f3, ab2b2822).
# The trusted base is the authority: candidate findings must be a subset
# of the base revision's plus what the merge-base already had (inherited,
# not introduced). Removals pass; any addition fails closed.
# Runs first so an unapproved baseline fails before the expensive checks.
if command -v bun >/dev/null 2>&1; then
  diff_base="$(bun "$REPO_ROOT/scripts/guard/check-baseline.ts" --print-base)" \
    || die "baseline additions are not approved (issue #1232)"
else
  die "bun is required for the baseline additions gate"
fi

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
    # Git Bash / MSYS2 / Cygwin on Windows report MINGW64_NT-*/MSYS_NT-*/
    # CYGWIN_NT-*; guard ships a windows-msvc zip asset instead of tar.gz.
    mingw*-x86_64|msys*-x86_64|cygwin*-x86_64)
                                    target="x86_64-pc-windows-msvc" ;;
    *) die "unsupported platform $os-$arch" ;;
  esac
  asset_ext="tar.gz"
  exe_name="guard"
  case "$target" in
    *windows*) asset_ext="zip"; exe_name="guard.exe" ;;
  esac
  asset="guard-${GUARD_VERSION#v}-${target}.${asset_ext}"
  base="https://github.com/rebuildup/guard/releases/download/${GUARD_VERSION}"
  bin_dir="$CACHE_DIR/bin/${GUARD_VERSION}-${target}"
  guard_bin="$bin_dir/$exe_name"
  if [ ! -f "$guard_bin" ]; then
    mkdir -p "$bin_dir"
    tmp="$(mktemp -d)"
    curl -fsSL "$base/$asset" -o "$tmp/$asset"
    curl -fsSL "$base/$asset.sha256" -o "$tmp/$asset.sha256"
    (cd "$tmp" && shasum -a 256 -c "$asset.sha256" >/dev/null 2>&1 || sha256sum -c "$asset.sha256" >/dev/null)
    case "$asset_ext" in
      zip) unzip -q -o "$tmp/$asset" -d "$bin_dir" ;;
      *)   tar -xzf "$tmp/$asset" -C "$bin_dir" ;;
    esac
    # Release archives nest the binary under <asset-name>/.
    nested="$(find "$bin_dir" -type f -name "$exe_name" | head -1)"
    [ -n "$nested" ] || die "guard binary missing in $asset"
    chmod +x "$nested" 2>/dev/null || printf 'warn: chmod +x failed for %s\n' "$nested" >&2
    if [ "$nested" != "$guard_bin" ]; then
      ln -sf "$nested" "$guard_bin" 2>/dev/null || cp "$nested" "$guard_bin"
    fi
    rm -rf "$tmp"
  fi
fi
[ -x "$guard_bin" ] || die "guard binary not executable: $guard_bin"
[ "$("$guard_bin" --version)" = "guard ${GUARD_VERSION#v}" ] \
  || die "expected guard $GUARD_VERSION at $guard_bin"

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
  git init --quiet "$tmp/src"
  git -C "$tmp/src" fetch --quiet --depth 1 https://github.com/rebuildup/dotfiles.git "$GUARD_DOTFILES_REF"
  git -C "$tmp/src" archive FETCH_HEAD:rules > "$tmp/rules.tar"
  mkdir -p "$personal_rules"
  tar -xf "$tmp/rules.tar" -C "$personal_rules"
  rm -rf "$tmp"
fi
[ -f "$personal_rules/personal/structure/file-limit.json" ] \
  || die "personal rules catalog incomplete at $personal_rules"

# --- external checkers ----------------------------------------------------
# Several guard rules delegate to external linters (ast-grep/sg, oxlint,
# knip) and `cargo clippy`. Managed workstations resolve them through
# mise; CI runners do not, which surfaced as `diagnostic` failures with
# zero rule violations (issue #1146 review). When any checker is missing
# from PATH, install pinned copies under the cache dir and prepend their
# .bin — versions match the managed-workstation pins so rule coverage is
# identical across environments.
AST_GREP_VERSION="${GUARD_AST_GREP_VERSION:-0.51.3}"
OXLINT_VERSION="${GUARD_OXLINT_VERSION:-1.96.0}"
KNIP_VERSION="${GUARD_KNIP_VERSION:-6.52.0}"
tools_dir="$CACHE_DIR/tools"
tools_bin="$tools_dir/node_modules/.bin"
checker_missing=0
for tool in ast-grep sg oxlint knip; do
  command -v "$tool" >/dev/null 2>&1 || checker_missing=1
done
if ! cargo clippy --version >/dev/null 2>&1; then
  command -v rustup >/dev/null 2>&1 && rustup component add clippy >/dev/null
fi
if [ "$checker_missing" -eq 1 ] && [ ! -x "$tools_bin/oxlint" ]; then
  mkdir -p "$tools_dir"
  cat > "$tools_dir/package.json" <<JSON
{
  "private": true,
  "dependencies": {
    "@ast-grep/cli": "$AST_GREP_VERSION",
    "oxlint": "$OXLINT_VERSION",
    "knip": "$KNIP_VERSION"
  }
}
JSON
  (cd "$tools_dir" && bun install)
fi
if [ -d "$tools_bin" ]; then
  PATH="$tools_bin:$PATH"
  export PATH
fi

# Guard's clippy external check runs `cargo clippy --offline` once per
# Cargo workspace discovered in the index (vendor/ trees are skipped by
# the adapter). Warm every non-vendor workspace root so a cold CI runner
# does not fail closed on missing crates; member manifests resolve to
# their workspace root, so only manifests declaring `[workspace]` need
# a fetch.
if command -v cargo >/dev/null 2>&1 && cargo clippy --version >/dev/null 2>&1; then
  while IFS= read -r manifest; do
    [ -f "$manifest" ] || continue
    grep -q '^\[workspace\]' "$manifest" || continue
    case "/$manifest/" in
      */vendor/*) continue ;;
    esac
    dir="${manifest%/*}"
    [ "$dir" = "$manifest" ] && dir="."
    if [ -f "$dir/Cargo.lock" ]; then
      cargo fetch --locked --manifest-path "$manifest" \
        || echo "guard-check: warn: cargo fetch --locked failed for $manifest; the clippy external check may report a diagnostic" >&2
    else
      cargo fetch --manifest-path "$manifest" \
        || echo "guard-check: warn: cargo fetch failed for $manifest; the clippy external check may report a diagnostic" >&2
    fi
  done < <(git ls-files '*Cargo.toml' 2>/dev/null || :)
fi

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
    { "path": "$common_gen", "min_rules": 19 },
    { "path": "$personal_rules", "min_rules": 2 }
  ]
}
JSON

# --- check ----------------------------------------------------------------
echo "guard-check: binary=$guard_bin common=$GUARD_ASKILLS_REF personal=$GUARD_DOTFILES_REF"
GUARD_CONFIG_DIR="$config_dir" "$guard_bin" check --all --base "$diff_base" --root "$REPO_ROOT"
