#!/usr/bin/env bash
# Contract + isolated E2E test for the hoxay-owned lifecycle
# (rebuildup/hoxay#1666 acceptance).
#
# Builds fake published releases (hoxay-<platform>.zip + manifest)
# under a temp dir, serves them through file:// feed overrides and
# drives install.sh / update.sh / rollback.sh against isolated
# HOXAY_STATE_DIR / HOXAY_APPS_DIR with HOXAY_LIFECYCLE_ISOLATED=1 —
# the user's real install, Launch Services registrations and herdr
# session are never touched (rebuildup/hoxay#1606).
#
# Covered contract points:
#   - platform asset name resolution + stable-tag gate
#   - manifest commit/sha256 verification, wrong-checksum rejection,
#     missing-platform-asset rejection
#   - marker formats: current / previous / installed / pending
#   - stage-only update leaves the installed app untouched
#   - --apply performs the staged swap; rollback restores previous
#   - install/rollback refuse to replace a running managed app
#     without --allow-restart / HOXAY_ALLOW_RESTART consent
#
# macOS only (the POSIX lifecycle uses ditto/PlistBuddy/lsregister);
# exits 0 with a skip notice elsewhere so ci.sh can call it anywhere.
set -euo pipefail

# This suite lives in lifecycle/tests/; the scripts under test are its
# parent directory.
HERE="$(cd "$(dirname "$0")/.." && pwd)"

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "[contract-test] skip: hoxay POSIX lifecycle is macOS-only"
  exit 0
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/hoxay-lifecycle-test-XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

# Feed/state overrides must be exported BEFORE sourcing state.sh —
# it captures RELEASES_API / RELEASE_DL_BASE at source time.
export HOXAY_STATE_DIR="$WORK/state"
export HOXAY_APPS_DIR="$WORK/apps"
export HOXAY_LIFECYCLE_ISOLATED=1
export HOXAY_RELEASES_API="file://$WORK/feed/latest.json"
export HOXAY_RELEASE_DOWNLOAD_BASE="file://$WORK/feed/download"

# shellcheck source=lifecycle/state.sh
. "$HERE/state.sh"

mkdir -p "$HOXAY_STATE_DIR" "$HOXAY_APPS_DIR" "$WORK/feed/download"

ASSET="$(platform_asset)"

pass() { printf '[contract-test] ok: %s\n' "$*"; }
fail() { printf '[contract-test] FAIL: %s\n' "$*" >&2; exit 1; }

expect_fail() { # $1 = description, $2 = expected stderr substring, rest = command
  local desc="$1" pattern="$2"
  shift 2
  local out status=0
  out="$("$@" 2>&1)" || status=$?
  [[ $status -ne 0 ]] || fail "$desc: expected failure but command succeeded"
  printf '%s\n' "$out" | grep -qF "$pattern" \
    || fail "$desc: rejected for the wrong reason: $out"
  pass "$desc"
}

stop_pid() { # best-effort kill; always returns 0
  if [[ -n "${1:-}" ]] && kill "$1" 2>/dev/null; then
    :
  fi
  return 0
}

# --- fixture builders -------------------------------------------------

# make_release <tag> <version-string> <commit> [corrupt-sha]
# Writes feed/download/<tag>/{hoxay-release-manifest.json,$ASSET}.
# The payload exe prints its version for --version and otherwise
# stays alive (sleep child) so tests can simulate a running app.
make_release() {
  local tag="$1" ver="$2" commit="$3" corrupt="${4:-}"
  local dir="$WORK/feed/download/$tag"
  local app="$WORK/build/$tag/hoxay.app"
  mkdir -p "$dir" "$app/Contents/MacOS"

  cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>$CPUI_BUNDLE_ID</string>
  <key>CFBundleExecutable</key><string>hoxay</string>
  <key>CFBundleName</key><string>hoxay</string>
  <key>CFBundleDisplayName</key><string>hoxay</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$ver</string>
</dict></plist>
EOF
  cat > "$app/Contents/MacOS/hoxay" <<EOF
#!/bin/sh
if [ "\$1" = "--version" ]; then
  echo "hoxay-fixture $ver"
else
  sleep 300 &
  wait
fi
EOF
  chmod +x "$app/Contents/MacOS/hoxay"

  local zip="$dir/$ASSET"
  ditto -c -k --keepParent "$app" "$zip"
  local sha
  sha="$(shasum -a 256 "$zip" | awk '{print $1}')"
  if [[ -n "$corrupt" ]]; then
    sha="0000000000000000000000000000000000000000000000000000000000000000"
  fi

  cat > "$dir/hoxay-release-manifest.json" <<EOF
{
  "schema": 1,
  "product": "hoxay",
  "flavor": "cpui",
  "version": "$ver",
  "tag": "$tag",
  "commit": "$commit",
  "published_at": "2026-01-01T00:00:00Z",
  "assets": [
    { "file": "$ASSET", "os": "macos", "arch": "arm64",
      "sha256": "$sha", "bytes": 1 }
  ]
}
EOF
}

app_version() { # $1 = installed app path — exits fast via --version
  "$1/Contents/MacOS/hoxay" --version 2>/dev/null | head -1
}

# --- unit-level contract ----------------------------------------------

is_stable_tag v1.2.3 || fail "is_stable_tag rejected a stable tag"
if is_stable_tag v1.2.3-rc.1; then fail "is_stable_tag accepted a prerelease tag"; fi
if is_stable_tag 1.2.3; then fail "is_stable_tag accepted a tag without v prefix"; fi
pass "stable-tag gate (vX.Y.Z only)"

[[ "$ASSET" == hoxay-macos-*.zip ]] || fail "unexpected platform asset: $ASSET"
pass "platform asset resolution -> $ASSET"

make_release v9.9.1 9.9.1 fixturecommit0001
manifest="$WORK/feed/download/v9.9.1/hoxay-release-manifest.json"
[[ "$(manifest_asset_sha "$manifest" "$ASSET")" =~ ^[0-9a-f]{64}$ ]] \
  || fail "manifest_asset_sha did not resolve the asset entry"
pass "manifest asset sha256 resolution"

# --- feed resolution ---------------------------------------------------

printf '{"tag_name":"v9.9.2"}\n' > "$WORK/feed/latest.json"
make_release v9.9.2 9.9.2 fixturecommit0002
[[ "$(resolve_tag "")" == "v9.9.2" ]] || fail "resolve_tag did not pick latest release"
[[ "$(resolve_tag "v9.9.1")" == "v9.9.1" ]] || fail "resolve_tag ignored explicit tag"
pass "release tag resolution (latest + explicit)"

# --- install ------------------------------------------------------------

"$HERE/install.sh" v9.9.1 --allow-restart
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.1" ]] || fail "current marker wrong after install"
[[ "$(sed -n '2p' "$HOXAY_STATE_DIR/installed")" == "fixturecommit0001" ]] \
  || fail "installed marker missing commit"
[[ ! -e "$HOXAY_STATE_DIR/pending" ]] || fail "unexpected pending marker after install"
installed_app="$HOXAY_APPS_DIR/hoxay.app"
[[ -d "$installed_app" ]] || fail "hoxay.app not staged into apps dir"
[[ "$(app_version "$installed_app")" == "hoxay-fixture 9.9.1" ]] \
  || fail "installed app is not the v9.9.1 payload"
[[ "$(bundle_id_of "$installed_app")" == "$CPUI_BUNDLE_ID" ]] \
  || fail "bundle id not preserved"
pass "install v9.9.1 (markers + staged app + payload identity)"

# --- staged update -----------------------------------------------------

"$HERE/update.sh" v9.9.2
[[ "$(cat "$HOXAY_STATE_DIR/pending")" == *"name=v9.9.2"* ]] \
  || fail "pending marker missing staged release name"
[[ "$(cat "$HOXAY_STATE_DIR/pending")" == *"commit=fixturecommit0002"* ]] \
  || fail "pending marker missing staged commit"
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.1" ]] \
  || fail "stage-only update moved the current pointer"
[[ "$(app_version "$installed_app")" == "hoxay-fixture 9.9.1" ]] \
  || fail "stage-only update replaced the installed app"
pass "update.sh stage-only (pending marker, app untouched)"

# --- apply ---------------------------------------------------------------

"$HERE/update.sh" --apply
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.2" ]] || fail "apply did not move current"
[[ "$(cat "$HOXAY_STATE_DIR/previous")" == "v9.9.1" ]] || fail "apply did not record previous"
[[ ! -e "$HOXAY_STATE_DIR/pending" ]] || fail "pending marker survived apply"
[[ "$(app_version "$installed_app")" == "hoxay-fixture 9.9.2" ]] \
  || fail "applied app is not the v9.9.2 payload"
pass "update.sh --apply (swap + previous pointer)"

# --- rollback -------------------------------------------------------------

"$HERE/rollback.sh" --allow-restart
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.1" ]] || fail "rollback did not restore current"
[[ "$(app_version "$installed_app")" == "hoxay-fixture 9.9.1" ]] \
  || fail "rolled-back app is not the v9.9.1 payload"
[[ "$(cat "$HOXAY_STATE_DIR/previous")" == "v9.9.2" ]] \
  || fail "rollback did not keep v9.9.2 as the new previous"
pass "rollback.sh (payload + pointers restored)"

# --- negative: apply with nothing staged ---------------------------------

expect_fail "update.sh --apply with no pending" \
  "no staged update" \
  "$HERE/update.sh" --apply

# --- negative: corrupt checksum ------------------------------------------

make_release v9.9.3 9.9.3 fixturecommit0003 corrupt
expect_fail "checksum mismatch rejected" \
  "checksum mismatch" \
  "$HERE/update.sh" v9.9.3
[[ ! -e "$HOXAY_STATE_DIR/pending" ]] || fail "failed stage left a pending marker"
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.1" ]] \
  || fail "failed stage moved the current pointer"
pass "failed stage left markers and app untouched"

# --- negative: missing platform asset ------------------------------------

missing_dir="$WORK/feed/download/v9.9.4"
mkdir -p "$missing_dir"
cat > "$missing_dir/hoxay-release-manifest.json" <<EOF
{ "schema": 1, "product": "hoxay", "flavor": "cpui", "version": "9.9.4",
  "tag": "v9.9.4", "commit": "fixturecommit0004",
  "published_at": "2026-01-01T00:00:00Z", "assets": [] }
EOF
expect_fail "release without a platform asset rejected" \
  "no artifact for this platform" \
  "$HERE/update.sh" v9.9.4

# --- negative: non-stable tag ---------------------------------------------

expect_fail "prerelease tag refused" \
  "not a stable release tag" \
  "$HERE/update.sh" v9.9.4-rc.1

# --- consent: running managed app ----------------------------------------

# Start the installed fixture app so pgrep sees a "running" managed app.
"$installed_app/Contents/MacOS/hoxay" >/dev/null 2>&1 &
fixture_pid=$!
sleep 1
fixture_child="$(pgrep -P "$fixture_pid" 2>/dev/null | head -1)"
pgrep -f "$installed_app/Contents/MacOS/hoxay" >/dev/null \
  || fail "fixture app did not stay running for the consent check"

expect_fail "install refuses to replace a running app without consent" \
  "without consent" \
  "$HERE/install.sh" v9.9.1
expect_fail "rollback refuses to replace a running app without consent" \
  "without consent" \
  "$HERE/rollback.sh"

# Consent granted: --allow-restart quits the fixture and completes.
"$HERE/install.sh" v9.9.1 --allow-restart
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.1" ]] \
  || fail "consented reinstall did not complete"
pass "install --allow-restart performs the consented replace"

stop_pid "$fixture_pid"
stop_pid "$fixture_child"

# --- migration: pc-setup-managed install -> artifact lifecycle -----------
#
# Simulates the pre-#1666 world: releases/<name> is a source checkout
# whose build output lives under native-dist.noindex/, and the marker
# files were written by pc-setup's scripts (identical contract). The
# artifact lifecycle must stage/apply on top and roll back across the
# boundary (rebuildup/hoxay#1664 migration path).

legacy_rel="$HOXAY_STATE_DIR/releases/v0.10.3"
legacy_src="$legacy_rel/native-dist.noindex/hoxay-cpui.app"
mkdir -p "$legacy_src/Contents/MacOS"
cat > "$legacy_src/Contents/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>com.github.rebuildup.herdr-t3.cpui</string>
  <key>CFBundleExecutable</key><string>hoxay-cpui</string>
  <key>CFBundleName</key><string>hoxay</string>
  <key>CFBundleDisplayName</key><string>hoxay</string>
  <key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
EOF
cat > "$legacy_src/Contents/MacOS/hoxay-cpui" <<'EOF'
#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "hoxay-fixture 0.10.3-legacy"
else
  sleep 300 &
  wait
fi
EOF
chmod +x "$legacy_src/Contents/MacOS/hoxay-cpui"

[[ "$(release_app_of "$HOXAY_STATE_DIR" v0.10.3)" == "$legacy_src" ]] \
  || fail "release_app_of did not resolve the pc-setup checkout layout"
pass "release_app_of resolves pc-setup native-dist layout"

# Rewrite the markers/apps dir to the legacy managed state.
rm -rf "$installed_app"
ditto "$legacy_src" "$installed_app"
printf 'v0.10.3\n' > "$HOXAY_STATE_DIR/current"
printf '%s\n' "$installed_app" > "$HOXAY_STATE_DIR/current_app"
printf 'v0.10.3\nlegacycommit0000\n' > "$HOXAY_STATE_DIR/installed"
printf 'cpui\n' > "$HOXAY_STATE_DIR/flavor"

make_release v9.9.5 9.9.5 fixturecommit0005
"$HERE/update.sh" v9.9.5
"$HERE/update.sh" --apply
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.5" ]] \
  || fail "apply did not migrate the managed install to the artifact release"
[[ "$(cat "$HOXAY_STATE_DIR/previous")" == "v0.10.3" ]] \
  || fail "apply did not record the legacy release as previous"
[[ "$(app_version "$installed_app")" == "hoxay-fixture 9.9.5" ]] \
  || fail "migrated app is not the artifact payload"
pass "managed install migrated to artifact release (previous=v0.10.3)"

"$HERE/rollback.sh" --allow-restart
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v0.10.3" ]] \
  || fail "rollback did not restore the legacy release"
[[ "$(app_version "$installed_app")" == "hoxay-fixture 0.10.3-legacy" ]] \
  || fail "rolled-back app is not the legacy payload"
[[ "$(cat "$HOXAY_STATE_DIR/previous")" == "v9.9.5" ]] \
  || fail "rollback did not keep the artifact release as previous"
pass "rollback restored the pc-setup-managed payload across the boundary"

echo "[contract-test] all checks passed"
