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
  echo "{\"product\":\"hoxay\",\"version\":\"$ver\",\"commit\":\"$commit\"}"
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
  "$1/Contents/MacOS/hoxay" --version 2>/dev/null | head -1 \
    | sed -n 's/.*"version":"\([^"]*\)".*/\1/p'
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
[[ "$(app_version "$installed_app")" == "9.9.1" ]] \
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
[[ "$(app_version "$installed_app")" == "9.9.1" ]] \
  || fail "stage-only update replaced the installed app"
pass "update.sh stage-only (pending marker, app untouched)"

# --- apply ---------------------------------------------------------------

"$HERE/update.sh" --apply
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.2" ]] || fail "apply did not move current"
[[ "$(cat "$HOXAY_STATE_DIR/previous")" == "v9.9.1" ]] || fail "apply did not record previous"
[[ ! -e "$HOXAY_STATE_DIR/pending" ]] || fail "pending marker survived apply"
[[ "$(app_version "$installed_app")" == "9.9.2" ]] \
  || fail "applied app is not the v9.9.2 payload"
pass "update.sh --apply (swap + previous pointer)"

# --- rollback -------------------------------------------------------------

"$HERE/rollback.sh" --allow-restart
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.1" ]] || fail "rollback did not restore current"
[[ "$(app_version "$installed_app")" == "9.9.1" ]] \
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

# Start a fake "running" managed app: argv[0] is the installed exe
# path (exec -a), which is what managed_exe_pids verifies — the same
# identity a real hoxay process presents.
bash -c "exec -a '$installed_app/Contents/MacOS/hoxay' /bin/sleep 300" &
fixture_pid=$!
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
  echo '{"product":"hoxay","version":"0.10.3","commit":"legacycommit0000"}'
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
[[ "$(app_version "$installed_app")" == "9.9.5" ]] \
  || fail "migrated app is not the artifact payload"
pass "managed install migrated to artifact release (previous=v0.10.3)"

"$HERE/rollback.sh" --allow-restart
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v0.10.3" ]] \
  || fail "rollback did not restore the legacy release"
[[ "$(app_version "$installed_app")" == "0.10.3" ]] \
  || fail "rolled-back app is not the legacy payload"
[[ "$(cat "$HOXAY_STATE_DIR/previous")" == "v9.9.5" ]] \
  || fail "rollback did not keep the artifact release as previous"
pass "rollback restored the pc-setup-managed payload across the boundary"

# The fetch guard must not block re-staging a selected source-checkout
# release: it carries no artifact/ payload and no commit record, so
# there is no unverifiable artifact for `rm -rf` to destroy — the
# migration path stays intact (rebuildup/hoxay#1703 re-audit).
make_release v0.10.3 0.10.3 fixturecommit00103
"$HERE/update.sh" v0.10.3 >/dev/null
[[ -f "$HOXAY_STATE_DIR/releases/v0.10.3/commit" ]] \
  || fail "source-checkout re-stage did not record a commit"
[[ -d "$legacy_src" ]] \
  || fail "source-checkout re-stage destroyed the checkout payload"
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v0.10.3" ]] \
  || fail "source-checkout re-stage moved the current pointer"
pass "selected source-checkout release can still be re-staged"

# --- process identity contract (pc-setup#570/#573/#574 port) --------------
#
# managed_exe_pids is the only pid set lifecycle code may signal or
# count as "running": pgrep candidates verified by exact argv[0]
# identity, plus the ancestor walk pgrep cannot see. Fixtures fake
# argv[0] with `exec -a` — real processes, real ps/pgrep.

spawn_exe_pid() { # $1 = exe path -> sleeper pid whose argv[0] is $1
  bash -c "exec -a '$1' /bin/sleep 300" &
  SPAWNED_PID=$!
  # exec -a takes a beat: until it lands, ps still shows the bash -c
  # wrapper line. Wait (bounded) for the real argv[0] identity.
  local _ cmd
  for _ in $(seq 1 50); do
    cmd="$(ps -o command= -p "$SPAWNED_PID" 2>/dev/null | head -n1)"
    if [[ "$cmd" == "$1" || "$cmd" == "$1 "* ]]; then
      return 0
    fi
    sleep 0.1
  done
  return 1
}
SPAWNED_PID=""
fixture_pids=()
cleanup_fixtures() {
  local p
  for p in ${fixture_pids[@]+"${fixture_pids[@]}"}; do
    if ! kill "$p" 2>/dev/null; then
      printf 'warn: fixture pid %s already exited\n' "$p" >&2
    fi
  done
  fixture_pids=()
}
trap 'cleanup_fixtures; rm -rf "$WORK"' EXIT

id_apps="$WORK/id-apps"
mkdir -p "$id_apps/hoxay.app/Contents/MacOS"
id_exe="$id_apps/hoxay.app/Contents/MacOS/hoxay"
printf '#!/bin/sh\nexit 0\n' > "$id_exe"
chmod +x "$id_exe"
cat > "$id_apps/hoxay.app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>CFBundleExecutable</key><string>hoxay</string>
  <key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
EOF

# pid_runs_exe: exact argv[0] match passes; a process merely mentioning
# the exe path does not.
spawn_exe_pid "$id_exe" || fail "setup: exe-identity fixture never reached argv[0]"
fixture_pids+=("$SPAWNED_PID")
pid_runs_exe "$SPAWNED_PID" "$id_exe" \
  || fail "pid_runs_exe rejected an exact argv[0] match"
bash -c "exec -a 'vim $id_exe' /bin/sleep 300" &
mention_pid=$!; fixture_pids+=("$mention_pid")
pgrep -f "$id_exe" | grep -qx "$mention_pid" \
  || fail "setup: pgrep -f did not match the mention-only process"
pid_runs_exe "$mention_pid" "$id_exe" \
  && fail "pid_runs_exe accepted a mention-only process"
pass "pid_runs_exe verifies argv[0] identity, rejects path mentions"

# ancestor_pid_of_exe: the app that spawned the lifecycle is invisible
# to pgrep but must be found via the ps parent walk (GUI apply path).
cat > "$WORK/ancestor-child.sh" <<EOF
#!/usr/bin/env bash
. "$HERE/state.sh"
APPS_DIR="$id_apps"
echo "APPS:[\$(running_managed_apps)]"
echo "PID:[\$(ancestor_pid_of_exe "$id_exe")]"
EOF
chmod +x "$WORK/ancestor-child.sh"
anc_out="$WORK/ancestor.out"
# The wrapper needs a second command so bash cannot exec-optimize the
# script invocation away — the exec-a'd process must stay alive as the
# script's ancestor for the parent walk to find it.
bash -c "exec -a '$id_exe' bash -c 'bash \"$WORK/ancestor-child.sh\"; echo wrapper-done'" \
  >"$anc_out" 2>&1 &
anc_pid=$!
wait "$anc_pid"
anc_apps_out="$(sed -n 's/^APPS:\[\(.*\)\]$/\1/p' "$anc_out")"
anc_pid_out="$(sed -n 's/^PID:\[\(.*\)\]$/\1/p' "$anc_out")"
[[ "$anc_apps_out" == "$id_apps/hoxay.app" && "$anc_pid_out" == "$anc_pid" ]] \
  || fail "ancestor detection failed (apps='$anc_apps_out' pid='$anc_pid_out' want pid=$anc_pid)"
pass "ancestor app instance detected without pgrep visibility"

# Non-matching ancestor must not be reported.
bash -c "exec -a /usr/bin/true bash -c 'bash \"$WORK/ancestor-child.sh\"; echo wrapper-done'" \
  >"$WORK/ancestor-neg.out" 2>&1
# The still-running fixture sleeper above is a *sibling*, not an
# ancestor — running_managed_apps may list it; only the ancestor pid
# output must be empty.
[[ "$(sed -n 's/^PID:\[\(.*\)\]$/\1/p' "$WORK/ancestor-neg.out")" == "" ]] \
  || fail "non-matching ancestor was reported"
pass "non-matching ancestor not reported"

for p in "$SPAWNED_PID" "$mention_pid"; do
  if ! kill "$p" 2>/dev/null; then
    printf 'warn: fixture pid %s already exited\n' "$p" >&2
  fi
done
fixture_pids=()

# procpath_exe_pids fallback: a process launched via a RELATIVE exe
# path has argv[0] that never equals the absolute managed path —
# pgrep -f cannot see it and pid_runs_exe rejects it — yet the
# kernel-resolved executable path still points at the managed binary,
# so it must be owned (rebuildup/hoxay#1692). A compiled fixture is
# required: script exes' proc path resolves to the interpreter, and
# copied system binaries are killed by the OS.
if command -v cc >/dev/null 2>&1; then
  rel_apps="$WORK/rel-apps"
  rel_dir="$rel_apps/hoxay.app/Contents/MacOS"
  mkdir -p "$rel_dir"
  printf '#include <unistd.h>\nint main(void){sleep(300);return 0;}\n' \
    > "$WORK/sleeper.c"
  cc -O2 -o "$rel_dir/hoxay" "$WORK/sleeper.c"
  chmod +x "$rel_dir/hoxay"
  rel_exe="$rel_dir/hoxay"
  cat > "$rel_apps/hoxay.app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>CFBundleExecutable</key><string>hoxay</string>
  <key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
EOF
  ( cd "$rel_dir" && exec ./hoxay ) &
  rel_pid=$!
  fixture_pids+=("$rel_pid")
  for _ in $(seq 1 50); do
    procpath_exe_pids "$rel_exe" | grep -qx "$rel_pid" && break
    sleep 0.1
  done
  procpath_exe_pids "$rel_exe" | grep -qx "$rel_pid" \
    || fail "procpath_exe_pids missed a relative-path launch"
  managed_exe_pids "$rel_exe" | grep -qx "$rel_pid" \
    || fail "managed_exe_pids missed a relative-path launch"
  pid_runs_exe "$rel_pid" "$rel_exe" \
    && fail "pid_runs_exe matched a relative argv[0]; the blind spot this test proves is gone"
  pass "proc-path fallback detects relative-path launches invisible to argv[0]"

  # The proc-path-matched pid must also be signalable:
  # quit_running_app's pre-signal re-verification accepts proc-path
  # identity, otherwise the process is detected but never terminated.
  quit_running_app "$rel_apps/hoxay.app"
  if kill -0 "$rel_pid" 2>/dev/null; then
    kill -9 "$rel_pid" 2>/dev/null
    fail "quit_running_app left a proc-path-matched relative-path process running"
  fi
  fixture_pids=()
  pass "quit_running_app terminates proc-path-matched processes"
else
  echo "[contract-test] note: cc unavailable; proc-path fallback checks skipped"
fi

# --- stage_app double failure preserves the previous bundle (pc-setup#581)

mvbin="$WORK/mvbin"; mkdir -p "$mvbin"
cat > "$mvbin/mv" <<'EOF'
#!/usr/bin/env bash
# Fail the staged->dst rename AND the backup->dst restore; the park
# step (dst -> .replaced-*) must still succeed.
case "$1" in
  *.staging-*|*.replaced-*) exit 1 ;;
esac
exec /bin/mv "$@"
EOF
chmod +x "$mvbin/mv"

swap_src="$WORK/swap-src.app" swap_dst="$WORK/apps-swap/hoxay.app"
mkdir -p "$WORK/apps-swap"
cp -R "$id_apps/hoxay.app" "$swap_src"
cp -R "$id_apps/hoxay.app" "$swap_dst"
printf 'previous-bundle\n' > "$swap_dst/Contents/MacOS/ORIGINAL"
cat > "$WORK/stage-child.sh" <<EOF
#!/usr/bin/env bash
. "$HERE/state.sh"
APPS_DIR="$WORK/apps-swap"
STATE_DIR="$WORK/state"
stage_app "$swap_src" "$swap_dst"
EOF
set +e
PATH="$mvbin:$PATH" bash "$WORK/stage-child.sh" >"$WORK/stage-swap.log" 2>&1
swap_rc=$?
set -e
[[ $swap_rc -ne 0 ]] || fail "stage_app double failure exited 0"
[[ ! -e "$swap_dst" ]] || fail "stage_app left a dst after double failure"
compgen -G "$swap_dst.replaced-*" >/dev/null \
  || fail "stage_app did not preserve the previous bundle"
grep -qF "recover with: mv" "$WORK/stage-swap.log" \
  || fail "stage_app double failure did not report the recovery path"
pass "stage_app swap+restore failure preserves bundle and reports recovery"

# --- apply-result marker + running-app apply E2E --------------------------
#
# update.sh --apply with the managed app running must: quit it via the
# verified pid set, swap, relaunch through launch.sh's HOXAY_EXPECT_
# RESTART check (stubbed `open` spawns a new argv[0]-verified sleeper),
# prove a NEW pid appeared and the running exe reports the pending
# commit — then write apply-result=ok. Any broken leg writes
# apply-result=failed and exits non-zero.

stub_bin="$WORK/stub-bin"; mkdir -p "$stub_bin"
cat > "$stub_bin/open" <<'EOF'
#!/usr/bin/env bash
# Stub for LaunchServices `open`: spawn a sleeper whose argv[0] is the
# app's executable path, like a real relaunch would. The target is the
# LAST argument — launch.sh may pass --env pairs before it.
app="${@: -1}"
plist="$app/Contents/Info.plist"
exe="$(/usr/libexec/PlistBuddy -c 'Print CFBundleExecutable' "$plist" 2>/dev/null)"
[[ -n "$exe" ]] || exit 1
bash -c "exec -a '$app/Contents/MacOS/$exe' /bin/sleep 300" &
exit 0
EOF
chmod +x "$stub_bin/open"

# Fresh isolated install of v9.9.2, then stage v9.9.3 and apply while a
# fake "running" instance (argv[0] = installed exe path) exists.
make_release v9.9.3 9.9.3 fixturecommit0003
"$HERE/install.sh" v9.9.2 --allow-restart >/dev/null
"$HERE/update.sh" v9.9.3 >/dev/null

spawn_exe_pid "$installed_app/Contents/MacOS/hoxay" \
  || fail "setup: apply-fixture exe never reached argv[0]"
apply_pid=$SPAWNED_PID; fixture_pids+=("$apply_pid")
sleep 0.5

set +e
PATH="$stub_bin:$PATH" "$HERE/update.sh" --apply >"$WORK/apply-running.log" 2>&1
apply_rc=$?
set -e
[[ $apply_rc -eq 0 ]] || fail "apply with running app failed: $(cat "$WORK/apply-running.log")"
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.3" ]] \
  || fail "apply did not move current to v9.9.3"
[[ "$(cat "$HOXAY_STATE_DIR/apply-result")" == *"status=ok"* ]] \
  || fail "apply-result marker missing or not ok"
# The pre-apply sleeper must be dead; a NEW sleeper on the same exe
# path must exist (spawned by the open stub).
kill -0 "$apply_pid" 2>/dev/null && fail "pre-apply process survived quit"
new_pids="$(managed_exe_pids "$installed_app/Contents/MacOS/hoxay")"
[[ -n "$new_pids" ]] || fail "no managed pid after relaunch"
for p in $new_pids; do fixture_pids+=("$p"); done
pass "apply with running app: quit verified, relaunched, apply-result=ok"

# apply-result failure leg: a payload exe that lost its executable bit
# is a preflight refusal — the staged exe cannot report its commit, so
# update.sh dies BEFORE quit/swap/marker writes. No apply-result is
# recorded (nothing was attempted), the pending marker survives for a
# fixed re-apply, and every pointer stays on v9.9.3
# (rebuildup/hoxay#1681 re-audit; update.ps1 parity).
make_release v9.9.6 9.9.6 fixturecommit0006
"$HERE/update.sh" v9.9.6 >/dev/null
chmod -x "$HOXAY_STATE_DIR/releases/v9.9.6/artifact/hoxay.app/Contents/MacOS/hoxay"
set +e
PATH="$stub_bin:$PATH" "$HERE/update.sh" --apply >"$WORK/apply-fail.log" 2>&1
fail_rc=$?
set -e
[[ $fail_rc -ne 0 ]] || fail "apply with unreadable staged exe exited 0"
grep -qF "cannot read commit identity" "$WORK/apply-fail.log" \
  || fail "unreadable staged exe rejected for the wrong reason: $(cat "$WORK/apply-fail.log")"
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.3" ]] \
  || fail "preflight refusal moved the current pointer"
[[ -f "$HOXAY_STATE_DIR/pending" ]] \
  || fail "preflight refusal consumed the pending marker"
[[ "$(cat "$HOXAY_STATE_DIR/apply-result")" == *"status=ok"* ]] \
  || fail "preflight refusal overwrote the previous apply-result"
[[ "$(app_version "$installed_app")" == "9.9.3" ]] \
  || fail "preflight refusal replaced the installed app"
pass "unreadable staged exe is refused before any mutation"

# Mid-apply failure still records apply-result=failed: the staged exe
# passes every preflight identity probe, but the bundle swap fails
# inside activate (the mv stub rejects staging renames). Pointers stay
# on v9.9.3 and the marker honestly reports failed — distinguishable
# from a preflight refusal.
make_release v9.9.9 9.9.9 fixturecommit0009
"$HERE/update.sh" v9.9.9 >/dev/null
set +e
PATH="$mvbin:$PATH" "$HERE/update.sh" --apply >"$WORK/apply-fail2.log" 2>&1
fail2_rc=$?
set -e
[[ $fail2_rc -ne 0 ]] || fail "apply with failing bundle swap exited 0"
[[ "$(cat "$HOXAY_STATE_DIR/apply-result")" == *"status=failed"* ]] \
  || fail "mid-apply failure did not record apply-result=failed"
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.3" ]] \
  || fail "failed apply moved the current pointer"
# The failed swap parked the previous bundle next to the apps dir —
# restore it so later legs see the v9.9.3 install again (the park is
# the documented recovery path, exercised above).
restore="$(compgen -G "$HOXAY_APPS_DIR/hoxay.app.replaced-*" | head -1)"
if [[ -n "$restore" ]]; then
  mv "$restore" "$HOXAY_APPS_DIR/hoxay.app"
fi
[[ "$(app_version "$installed_app")" == "9.9.3" ]] \
  || fail "restored install is not the v9.9.3 payload"
pass "mid-apply failure is explicit: apply-result=failed, pointers preserved"

# --- same-tag re-stage is non-destructive ----------------------------------

sentinel="$HOXAY_STATE_DIR/releases/v9.9.3/artifact/SENTINEL"
printf 'keep\n' > "$sentinel"
restage_out="$("$HERE/update.sh" v9.9.3 2>&1)"
printf '%s\n' "$restage_out" | grep -q "already fetched" \
  || fail "same-tag re-stage re-downloaded instead of keeping the payload"
[[ -f "$sentinel" ]] \
  || fail "re-staging the fetched release destroyed the existing payload"
pass "same-tag re-stage keeps the existing artifact payload"

# --- preflight: pending commit vs releases/<name>/commit mismatch ---------
# A tampered pending marker or replaced payload must be refused BEFORE
# quit/swap/marker writes — old app, pointers and the pending marker
# itself all preserved (rebuildup/hoxay#1681 re-audit; update.ps1
# parity since rebuildup/hoxay#1682).
make_release v9.9.7 9.9.7 fixturecommit0007
"$HERE/update.sh" v9.9.7 >/dev/null
printf 'tamperedcommit\n' > "$HOXAY_STATE_DIR/releases/v9.9.7/commit"
set +e
"$HERE/update.sh" --apply >"$WORK/apply-preflight1.log" 2>&1
pf1_rc=$?
set -e
[[ $pf1_rc -ne 0 ]] || fail "pending/release commit mismatch apply exited 0"
grep -qF "pending commit mismatch" "$WORK/apply-preflight1.log" \
  || fail "commit-marker mismatch rejected for the wrong reason: $(cat "$WORK/apply-preflight1.log")"
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.3" ]] \
  || fail "preflight refusal moved the current pointer"
[[ -f "$HOXAY_STATE_DIR/pending" ]] \
  || fail "preflight refusal consumed the pending marker"
[[ "$(app_version "$installed_app")" == "9.9.3" ]] \
  || fail "preflight refusal replaced the installed app"
pass "apply refuses pending/release commit mismatch before any mutation"

# --- preflight: staged exe reports a different commit ---------------------
# pending and releases/<name>/commit agree, but the payload exe itself
# reports another commit — marker agreement alone cannot prove the
# artifact bytes.
make_release v9.9.8 9.9.8 fixturecommit0008
"$HERE/update.sh" v9.9.8 >/dev/null
cat > "$HOXAY_STATE_DIR/releases/v9.9.8/artifact/hoxay.app/Contents/MacOS/hoxay" <<'EOF'
#!/bin/sh
if [ "$1" = "--version" ]; then
  echo '{"product":"hoxay","version":"9.9.8","commit":"evilcommit0000"}'
else
  sleep 300 &
  wait
fi
EOF
chmod +x "$HOXAY_STATE_DIR/releases/v9.9.8/artifact/hoxay.app/Contents/MacOS/hoxay"
set +e
"$HERE/update.sh" --apply >"$WORK/apply-preflight2.log" 2>&1
pf2_rc=$?
set -e
[[ $pf2_rc -ne 0 ]] || fail "staged exe commit mismatch apply exited 0"
grep -qF "staged exe reports commit" "$WORK/apply-preflight2.log" \
  || fail "exe commit mismatch rejected for the wrong reason: $(cat "$WORK/apply-preflight2.log")"
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.3" ]] \
  || fail "preflight refusal moved the current pointer"
[[ -f "$HOXAY_STATE_DIR/pending" ]] \
  || fail "preflight refusal consumed the pending marker"
[[ "$(app_version "$installed_app")" == "9.9.3" ]] \
  || fail "preflight refusal replaced the installed app"
pass "apply refuses staged exe commit mismatch before any mutation"

# --- preflight: artifact pending without commit identity ------------------
# flavor=cpui pendings must carry a real commit: `unknown` or a missing
# commit line used to skip BOTH identity checks and reach activate
# (rebuildup/hoxay#1703 re-audit). Electron keeps the legacy exemption.
# releases/v9.9.8 is still staged from the previous section with a
# payload that would apply cleanly — the only defect is the marker.
rm -f "$HOXAY_STATE_DIR/apply-result"
cat > "$HOXAY_STATE_DIR/pending" <<'EOF'
name=v9.9.8
commit=unknown
flavor=cpui
EOF
set +e
"$HERE/update.sh" --apply >"$WORK/apply-unknown.log" 2>&1
pu_rc=$?
set -e
[[ $pu_rc -ne 0 ]] || fail "cpui pending with commit=unknown apply exited 0"
grep -qF "no commit identity" "$WORK/apply-unknown.log" \
  || fail "unknown-commit pending rejected for the wrong reason: $(cat "$WORK/apply-unknown.log")"
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.3" ]] \
  || fail "unknown-commit refusal moved the current pointer"
[[ "$(cat "$HOXAY_STATE_DIR/pending")" == *"commit=unknown"* ]] \
  || fail "unknown-commit refusal consumed the pending marker"
[[ "$(app_version "$installed_app")" == "9.9.3" ]] \
  || fail "unknown-commit refusal replaced the installed app"

cat > "$HOXAY_STATE_DIR/pending" <<'EOF'
name=v9.9.8
flavor=cpui
EOF
set +e
"$HERE/update.sh" --apply >"$WORK/apply-nocommit.log" 2>&1
pnc_rc=$?
set -e
[[ $pnc_rc -ne 0 ]] || fail "cpui pending with missing commit apply exited 0"
grep -qF "no commit identity" "$WORK/apply-nocommit.log" \
  || fail "missing-commit pending rejected for the wrong reason: $(cat "$WORK/apply-nocommit.log")"
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.3" ]] \
  || fail "missing-commit refusal moved the current pointer"
[[ ! -e "$HOXAY_STATE_DIR/apply-result" ]] \
  || { rm -f "$HOXAY_STATE_DIR/apply-result"; fail "missing-commit refusal wrote apply-result"; }
pass "apply refuses artifact pending without commit identity before any mutation"

# Restore a valid pending marker for the sections that follow.
"$HERE/update.sh" v9.9.8 >/dev/null

# --- fetch guard: selected tag with a divergent manifest commit -----------
# current=v9.9.3 is selected; its fetched payload recorded
# fixturecommit0003. A manifest now claiming fixturecommit9999 must NOT
# trigger an rm -rf of the live payload — the re-stage is refused and
# the artifact stays byte-identical (same-current-ref non-destructive
# contract, rebuildup/hoxay#1681 re-audit).
make_release v9.9.3 9.9.3 fixturecommit9999
sel_sentinel="$HOXAY_STATE_DIR/releases/v9.9.3/artifact/SEL-SENTINEL"
printf 'keep\n' > "$sel_sentinel"
set +e
"$HERE/update.sh" v9.9.3 >"$WORK/restage-mismatch.log" 2>&1
rs_rc=$?
set -e
[[ $rs_rc -ne 0 ]] || fail "selected-tag commit mismatch re-stage exited 0"
grep -qF "refusing to replace selected release" "$WORK/restage-mismatch.log" \
  || fail "selected-tag mismatch rejected for the wrong reason: $(cat "$WORK/restage-mismatch.log")"
[[ -f "$sel_sentinel" ]] \
  || fail "refused re-stage destroyed the selected payload"
[[ "$(cat "$HOXAY_STATE_DIR/releases/v9.9.3/commit")" == "fixturecommit0003" ]] \
  || fail "refused re-stage rewrote the recorded commit"
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.3" ]] \
  || fail "refused re-stage moved the current pointer"
pass "selected-tag divergent manifest commit is refused non-destructively"

# --- fetch guard: selected artifact without a commit record ---------------
# current=v9.9.3 is selected and its artifact/ payload exists, but the
# commit record is gone — identity cannot be confirmed, so the re-stage
# must be refused BEFORE `rm -rf "$dest/artifact"` rather than falling
# through the `-f commit` guard (rebuildup/hoxay#1703 re-audit). The
# manifest below even agrees with the originally recorded commit: a
# missing record is unverifiable regardless.
rm "$HOXAY_STATE_DIR/releases/v9.9.3/commit"
guard_sentinel="$HOXAY_STATE_DIR/releases/v9.9.3/artifact/GUARD-SENTINEL"
printf 'keep\n' > "$guard_sentinel"
make_release v9.9.3 9.9.3 fixturecommit0003
set +e
"$HERE/update.sh" v9.9.3 >"$WORK/restage-nocommit.log" 2>&1
rnc_rc=$?
set -e
[[ $rnc_rc -ne 0 ]] || fail "selected artifact without commit record re-stage exited 0"
grep -qF "refusing to replace selected release" "$WORK/restage-nocommit.log" \
  || fail "missing-record selected re-stage rejected for the wrong reason: $(cat "$WORK/restage-nocommit.log")"
[[ -f "$guard_sentinel" ]] \
  || fail "missing-record refusal destroyed the selected payload"
[[ ! -e "$HOXAY_STATE_DIR/releases/v9.9.3/commit" ]] \
  || fail "missing-record refusal wrote a commit record"
[[ "$(cat "$HOXAY_STATE_DIR/current")" == "v9.9.3" ]] \
  || fail "missing-record refusal moved the current pointer"
printf 'fixturecommit0003\n' > "$HOXAY_STATE_DIR/releases/v9.9.3/commit"
pass "selected artifact without commit record is refused non-destructively"

# Unselected stale dirs may still be replaced: v9.9.6 was fetched but
# never selected — its recorded commit disagrees with a rewritten
# manifest, and the payload is replaced rather than refused.
make_release v9.9.6 9.9.6 fixturecommit9996
"$HERE/update.sh" v9.9.6 >/dev/null
[[ "$(cat "$HOXAY_STATE_DIR/releases/v9.9.6/commit")" == "fixturecommit9996" ]] \
  || fail "unselected divergent re-stage was refused or kept the old commit"
pass "unselected release dir may be replaced on commit divergence"

# --- plugin converge hook (rebuildup/hoxay#1675) --------------------------
# HOXAY_PLUGIN_SET points converge_plugins at a stub so the real
# pluginSet.sh — and the user's real herdr plugin state — is never
# touched. HOXAY_LIFECYCLE_ISOLATED=1 (set for the whole suite) must
# suppress convergence entirely (#1606).

plugin_stub="$WORK/plugin-set-stub.sh"
plugin_log="$WORK/plugin-set.log"
cat > "$plugin_stub" <<EOF
#!/usr/bin/env bash
echo "stub \$*" >> "$plugin_log"
exit "\${STUB_RC:-0}"
EOF
chmod +x "$plugin_stub"

# Isolated runs never converge, even with a stub configured.
(
  HOXAY_PLUGIN_SET="$plugin_stub" converge_plugins
)
[[ ! -f "$plugin_log" ]] \
  || fail "isolated converge_plugins ran the plugin set script"
pass "isolated install skips plugin convergence"

# Non-isolated converge invokes the stub with --all.
(
  unset HOXAY_LIFECYCLE_ISOLATED
  HOXAY_PLUGIN_SET="$plugin_stub" converge_plugins
)
[[ -f "$plugin_log" ]] && grep -q -- "--all" "$plugin_log" \
  || fail "converge_plugins did not run the plugin set with --all"
pass "activate-path converge runs pluginSet --all"

# Plugin failure is best-effort: converge_plugins still succeeds.
rm -f "$plugin_log"
(
  unset HOXAY_LIFECYCLE_ISOLATED
  HOXAY_PLUGIN_SET="$plugin_stub" STUB_RC=1 converge_plugins
) || fail "converge_plugins propagated a plugin failure"
pass "plugin converge failure does not fail the lifecycle"

# A missing plugin set script warns but does not fail.
(
  unset HOXAY_LIFECYCLE_ISOLATED
  HOXAY_PLUGIN_SET="$WORK/no-such-plugin-set.sh" converge_plugins
) || fail "missing pluginSet.sh failed the lifecycle"
pass "missing pluginSet.sh is a warning, not a failure"

# Wiring proof: activate_hoxay_app itself triggers convergence. LS
# registration is stubbed so nothing touches the real Launch Services
# database; the state/apps dirs are throwaway.
lsregister_stub="$WORK/lsregister-stub"
cat > "$lsregister_stub" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF
chmod +x "$lsregister_stub"
rm -f "$plugin_log"
wire_app="$WORK/build/v9.9.3/hoxay.app"
[[ -d "$wire_app" ]] || fail "fixture app missing for converge wiring test"
(
  unset HOXAY_LIFECYCLE_ISOLATED
  export HOXAY_PLUGIN_SET="$plugin_stub" LSREGISTER="$lsregister_stub"
  STATE_DIR="$WORK/wire-state" APPS_DIR="$WORK/wire-apps"
  CURRENT_FILE="$STATE_DIR/current" APP_FILE="$STATE_DIR/current_app"
  INSTALLED_FILE="$STATE_DIR/installed"
  mkdir -p "$STATE_DIR" "$APPS_DIR"
  activate_hoxay_app "v9.9.3-wire" "$wire_app" "deadbeef" "cpui"
)
[[ -f "$plugin_log" ]] && grep -q -- "--all" "$plugin_log" \
  || fail "activate_hoxay_app did not converge plugins"
[[ "$(cat "$WORK/wire-state/current")" == "v9.9.3-wire" ]] \
  || fail "wiring-test activate did not flip current"
pass "activate_hoxay_app converges plugins after a successful apply"

# --- Launch Services / bundle-id scoping under dir overrides (#1691) ---
# The whole suite runs with HOXAY_STATE_DIR/HOXAY_APPS_DIR overrides, so
# custom_lifecycle_dirs() is true here. Global lsregister sweeps and
# bundle-id quits assume the canonical single-install machine; under an
# override they must not run or they can unregister/quit a foreign
# managed install. LSREGISTER and osascript are stubbed to record calls.

ls_log="$WORK/lsregister-calls.log"
lsregister_rec="$WORK/lsregister-rec"
cat > "$lsregister_rec" <<'EOF'
#!/usr/bin/env bash
echo "lsregister $*" >> "$LSREGISTER_LOG"
exit 0
EOF
chmod +x "$lsregister_rec"

osa_log="$WORK/osascript-calls.log"
osa_stub_dir="$WORK/osa-stub"
mkdir -p "$osa_stub_dir"
cat > "$osa_stub_dir/osascript" <<'EOF'
#!/usr/bin/env bash
echo "osascript $*" >> "$OSA_LOG"
exit 0
EOF
chmod +x "$osa_stub_dir/osascript"

wire_app2="$WORK/build/v9.9.3/hoxay.app"
[[ -d "$wire_app2" ]] || fail "fixture app missing for #1691 test"

# register_active_app under dir overrides: no global -dump sweep and no
# -f registration — only the APPS_DIR-scoped handling may touch LS.
(
  unset HOXAY_LIFECYCLE_ISOLATED
  export LSREGISTER="$lsregister_rec" LSREGISTER_LOG="$ls_log"
  STATE_DIR="$WORK/sweep-state" APPS_DIR="$WORK/sweep-apps"
  CURRENT_FILE="$STATE_DIR/current" APP_FILE="$STATE_DIR/current_app"
  INSTALLED_FILE="$STATE_DIR/installed"
  mkdir -p "$STATE_DIR" "$APPS_DIR"
  register_active_app "$wire_app2"
)
[[ ! -s "$ls_log" ]] \
  || fail "register_active_app ran global LS operations under dir overrides: $(cat "$ls_log")"
pass "dir overrides skip the global Launch Services sweep"

# quit_running_app under dir overrides never uses the bundle-id tell —
# only path-scoped signals. managed_exe_pids is stubbed to report a pid
# twice (entry check + first grace poll) then nothing, so the function
# returns without signalling anything.
mpc="$WORK/managed-pids-count"
: > "$mpc"
(
  unset HOXAY_LIFECYCLE_ISOLATED
  export OSA_LOG="$osa_log" PATH="$osa_stub_dir:$PATH"
  managed_exe_pids() {
    local n
    n="$(cat "$mpc")"
    echo $((n + 1)) > "$mpc"
    [[ "$n" -lt 2 ]] && printf '424242\n'
    return 0
  }
  quit_running_app "$wire_app2"
)
[[ ! -s "$osa_log" ]] \
  || fail "quit_running_app used bundle-id quit under dir overrides: $(cat "$osa_log")"
pass "dir overrides skip the bundle-id quit tell"

# Control: the same quit path WITHOUT dir overrides does use the
# bundle-id tell (canonical single-install contract preserved). The
# osascript stub records the call; managed_exe_pids is stubbed the same
# way so no real process is ever signalled.
: > "$mpc"; rm -f "$osa_log"
(
  unset HOXAY_LIFECYCLE_ISOLATED HOXAY_STATE_DIR HOXAY_APPS_DIR \
    HERDR_T3_STATE_DIR HERDR_T3_APPS_DIR
  export OSA_LOG="$osa_log" PATH="$osa_stub_dir:$PATH"
  managed_exe_pids() {
    local n
    n="$(cat "$mpc")"
    echo $((n + 1)) > "$mpc"
    [[ "$n" -lt 2 ]] && printf '424242\n'
    return 0
  }
  quit_running_app "$wire_app2"
)
[[ -s "$osa_log" ]] && grep -q "tell application id" "$osa_log" \
  || fail "canonical quit path did not use the bundle-id tell"
pass "canonical install keeps the bundle-id quit tell"

cleanup_fixtures

echo "[contract-test] all checks passed"
