#!/usr/bin/env bash
# Shared helpers for the hoxay-owned lifecycle (macOS).
#
# Sourced by install.sh / update.sh / rollback.sh. This is the
# product-owned counterpart of pc-setup's hoxay/lifecycle component
# (rebuildup/hoxay#1666): it installs and updates hoxay from the
# published release *artifacts* — no git clone, no source build, no
# mise/bun/Rust toolchain — so a standalone machine needs only curl,
# ditto and the base OS tools that ship with macOS.
#
# The managed-state marker contract is identical to pc-setup's
# (current/previous/current_app/installed/pending/flavor under the
# state dir), so an existing pc-setup-managed install keeps working
# and the GUI updater reads the same files either way. pc-setup
# remains an optional external adapter: machines that still carry its
# deploy checkout can run its scripts, but the bundled lifecycle in
# the app is the canonical path.
#
# Artifact layout: $STATE_DIR/releases/<name>/artifact/hoxay.app —
# `releases/` also holds pc-setup source checkouts, so every lookup
# goes through release_app_of which understands both payload shapes.

BUNDLE_ID="com.github.rebuildup.herdr-t3"
CPUI_BUNDLE_ID="com.github.rebuildup.herdr-t3.cpui"
LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"

# Directory holding this lifecycle bundle — plugins/pluginSet.sh is a
# sibling shipped inside the same bundled lifecycle dir.
LIFECYCLE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# Release feed contract (mirrors crates/ui-cpui/src/state/update.rs and
# scripts/release/manifest.ts). HOXAY_RELEASES_API /
# HOXAY_RELEASE_DOWNLOAD_BASE exist for tests and mirrors.
RELEASES_API="${HOXAY_RELEASES_API:-https://api.github.com/repos/rebuildup/hoxay/releases/latest}"
RELEASE_DL_BASE="${HOXAY_RELEASE_DOWNLOAD_BASE:-https://github.com/rebuildup/hoxay/releases/download}"
RELEASE_MANIFEST="hoxay-release-manifest.json"

log() { printf '[hoxay] %s\n' "$*"; }
die() { log "ERROR: $*" >&2; exit 1; }

state_dir() {
  if [[ -n "${HOXAY_STATE_DIR:-}" ]]; then
    printf '%s' "$HOXAY_STATE_DIR"
  else
    printf '%s' "${XDG_DATA_HOME:-$HOME/.local/share}/hoxay"
  fi
}

legacy_state_dir() {
  printf '%s' "${HERDR_T3_STATE_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/herdr-t3}"
}

apps_dir() {
  if [[ -n "${HOXAY_APPS_DIR:-}" ]]; then
    printf '%s' "$HOXAY_APPS_DIR"
  elif [[ -n "${HERDR_T3_APPS_DIR:-}" ]]; then
    printf '%s' "$HERDR_T3_APPS_DIR"
  else
    printf '%s' "$HOME/Applications"
  fi
}

# One-time rename of the managed state dir — same contract as
# pc-setup's state.sh so pre-rename installs migrate transparently.
migrate_legacy_state_dir() {
  if [[ -n "${HOXAY_STATE_DIR:-}" ]]; then
    return 0
  fi
  local legacy current
  legacy="$(legacy_state_dir)"
  current="$(state_dir)"
  [[ "$legacy" == "$current" ]] && return 0
  [[ -e "$current" || ! -e "$legacy" ]] && return 0
  mv "$legacy" "$current" || die "cannot move legacy state dir $legacy -> $current"
  local app_file="$current/current_app"
  if [[ -f "$app_file" ]]; then
    local app
    app="$(cat "$app_file")"
    if [[ "$app" == "$legacy"* ]]; then
      printf '%s\n' "$current${app#"$legacy"}" > "$app_file"
    fi
  fi
  log "state dir renamed: $legacy -> $current"
}

bundle_id_of() { # $1 = .app path — empty when the plist is unreadable
  /usr/libexec/PlistBuddy -c "Print CFBundleIdentifier" "$1/Contents/Info.plist" 2>/dev/null || printf ''
}

is_managed_bundle_id() { # $1 = bundle id
  [[ "$1" == "$BUNDLE_ID" || "$1" == "$CPUI_BUNDLE_ID" ]]
}

app_executable_path() { # $1 = .app path
  local exe
  exe="$(/usr/libexec/PlistBuddy -c "Print CFBundleExecutable" "$1/Contents/Info.plist" 2>/dev/null || printf '')"
  [[ -z "$exe" ]] && return 0
  printf '%s/Contents/MacOS/%s' "$1" "$exe"
}

current_flavor() { # $1 = state dir
  local f="$1/flavor"
  if [[ -f "$f" ]]; then cat "$f"; else printf 'electron'; fi
}

# The name the app is staged under in the apps dir — the CPUI build
# ships hoxay-cpui.app but the managed product is hoxay.app
# (hoxay#1117). Release artifacts are already normalized to hoxay.app.
staged_app_name() { # $1 = built .app path
  if [[ "$(basename "$1")" == "hoxay-cpui.app" ]]; then
    printf 'hoxay.app'
  else
    basename "$1"
  fi
}

# Print every app in the apps dir carrying a managed bundle id.
apps_with_bundle_id() { # $1 = apps dir
  local app id
  for app in "$1"/*.app; do
    [[ -d "$app" ]] || continue
    id="$(bundle_id_of "$app")"
    is_managed_bundle_id "$id" && printf '%s\n' "$app"
  done
}

same_app_path() { # $1 = path a, $2 = path b
  [[ "$1" == "$2" ]] && return 0
  if [[ -d "$1" && -d "$2" ]]; then
    [[ "$(cd "$1" && pwd -P)" == "$(cd "$2" && pwd -P)" ]]
  else
    return 1
  fi
}

# Launch Services records for managed bundle ids — stale registrations
# for deleted checkouts must be unregistered too (pc-setup#479).
lsregister_managed_apps() {
  [[ -x "$LSREGISTER" ]] || return 0
  "$LSREGISTER" -dump 2>/dev/null | awk '
    /^identifier:/ { id=$0; sub(/^identifier:[ \t]+/, "", id); sub(/ \(0x[0-9a-f]+\)$/, "", id); next }
    /^path:/        { p=$0;  sub(/^path:[ \t]+/, "", p);  sub(/ \(0x[0-9a-f]+\)$/, "", p); next }
    /^-{5,}[ \t]*$/ {
      if (p != "" && id ~ /^com\.github\.rebuildup\.herdr-t3(\.cpui)?$/) print p "\t" id
      p=""; id=""
    }
    END { if (p != "" && id ~ /^com\.github\.rebuildup\.herdr-t3(\.cpui)?$/) print p "\t" id }
  ' | sort -u
}

spotlight_excluded() { # $1 = .app path — ancestor keeps it out of Spotlight
  local dir base
  dir="$(dirname "$1")"
  while :; do
    base="${dir##*/}"
    [[ -e "$dir/.metadata_never_index" ]] && return 0
    [[ "$base" == *.noindex || "$base" == .* && "$base" != "." && "$base" != ".." ]] && return 0
    [[ "$dir" == "/" ]] && break
    dir="$(dirname "$dir")"
  done
  return 1
}

ensure_never_index() { # $1 = directory
  [[ -d "$1" ]] || return 0
  if [[ ! -e "$1/.metadata_never_index" ]]; then
    : > "$1/.metadata_never_index"
  fi
}

# Exactly one managed bundle stays reachable through Launch Services /
# Spotlight — the staged app. Everything else is archived or
# unregistered (pc-setup#479 contract, unchanged). HOXAY_LIFECYCLE_
# ISOLATED=1 skips Launch Services entirely so contract tests and
# isolated verification never touch the user's real registrations
# (rebuildup/hoxay#1606).
register_active_app() { # $1 = active .app path; uses caller's STATE_DIR/APPS_DIR
  isolated_install && return 0
  local other archive legacy_archive dest n rec
  archive="$STATE_DIR/apps-archive.noindex"
  legacy_archive="$STATE_DIR/apps-archive"
  if [[ -d "$legacy_archive" ]]; then
    if [[ ! -e "$archive" ]]; then
      mv "$legacy_archive" "$archive" || log "warn: could not rename legacy apps archive"
    else
      local child
      for child in "$legacy_archive"/* "$legacy_archive"/.[!.]*; do
        [[ -e "$child" ]] || continue
        mv "$child" "$archive/" 2>/dev/null || log "warn: could not merge legacy archive entry: $child"
      done
      rmdir "$legacy_archive" 2>/dev/null || log "warn: could not remove legacy apps archive dir"
    fi
  fi

  for other in "$APPS_DIR"/*.app; do
    [[ -d "$other" ]] || continue
    [[ "$other" == "$1" ]] && continue
    is_managed_bundle_id "$(bundle_id_of "$other")" || continue
    if [[ -x "$LSREGISTER" ]]; then
      "$LSREGISTER" -u "$other" >/dev/null 2>&1 || log "warn: lsregister -u failed for $other"
    fi
    mkdir -p "$archive"
    dest="$archive/$(basename "$other")"
    n=2
    while [[ -e "$dest" ]]; do
      dest="$archive/$(basename "${other%.app}")-$n.app"
      n=$((n + 1))
    done
    if mv "$other" "$dest"; then
      log "archived non-canonical app: $other -> $dest"
    else
      log "warn: could not archive non-canonical app: $other"
    fi
  done

  # The global Launch Services sweep assumes the canonical
  # single-install machine. Under a state/apps-dir override it could
  # unregister a different managed install that belongs to another
  # state dir, so it is skipped entirely — the APPS_DIR-scoped loop
  # above already covers the isolated apps dir
  # (rebuildup/hoxay#1691).
  if ! custom_lifecycle_dirs; then
    while IFS=$'\t' read -r rec _; do
      [[ -n "$rec" ]] || continue
      same_app_path "$rec" "$1" && continue
      if [[ -x "$LSREGISTER" ]]; then
        "$LSREGISTER" -u "$rec" >/dev/null 2>&1 || log "warn: lsregister -u failed for $rec"
      fi
      log "unregistered non-canonical launch candidate: $rec"
    done < <(lsregister_managed_apps)

    if [[ -x "$LSREGISTER" ]]; then
      "$LSREGISTER" -f "$1" >/dev/null 2>&1 || log "warn: lsregister -f failed for $1"
    fi
  fi
}

# Quit a running app before its bundle is replaced. The app owns no herdr
# session, pane or agent: those keep running inside herdr.
quit_running_app() { # $1 = .app path
  local exe_path
  exe_path="$(app_executable_path "$1")"
  if [[ -z "$exe_path" ]]; then
    return 0
  fi
  # managed_exe_pids is the only pid set allowed here: it verifies exact
  # argv[0] identity before a pid can ever be signalled, and it includes
  # the ancestor instance pgrep cannot see
  # (rebuildup/pc-setup#570/#573 audit, ported for #1666).
  if [[ -z "$(managed_exe_pids "$exe_path")" ]]; then
    return 0
  fi
  log "quitting running $(basename "$1") before replacing it"
  # Graceful quit goes through Launch Services by bundle id — but only
  # for the canonical install. An isolated app shares its managed bundle
  # id with the user's real app, so a bundle-id tell could quit the wrong
  # process; the path-scoped signal below is the isolated mechanism. The
  # same applies under a state/apps-dir override even without
  # HOXAY_LIFECYCLE_ISOLATED (rebuildup/hoxay#1691).
  if ! isolated_install && ! custom_lifecycle_dirs; then
    local bid
    bid="$(bundle_id_of "$1")"
    if [[ -n "$bid" ]]; then
      if ! osascript -e "tell application id \"$bid\" to quit" >/dev/null 2>&1; then
        log "Launch Services quit for $bid failed; using path-scoped signal"
      fi
    fi
  fi
  local _
  for _ in $(seq 1 25); do
    if [[ -z "$(managed_exe_pids "$exe_path")" ]]; then
      return 0
    fi
    sleep 0.2
  done
  # Graceful quit failed; SIGTERM is safe for the same reason. Each pid
  # is re-verified against the exact executable identity immediately
  # before the signal — pgrep/pkill pattern matches alone are not proof
  # of ownership.
  local pid
  for pid in $(managed_exe_pids "$exe_path"); do
    if pid_is_exe "$pid" "$exe_path"; then
      if ! kill "$pid" 2>/dev/null; then
        log "could not signal pid $pid; it may have already exited"
      fi
    fi
  done
  for _ in $(seq 1 25); do
    if [[ -z "$(managed_exe_pids "$exe_path")" ]]; then
      return 0
    fi
    sleep 0.2
  done
  die "$(basename "$1") is still running; quit it and retry"
}

quit_running_apps() {
  local app
  while IFS= read -r app; do
    if [[ -n "$app" ]]; then
      quit_running_app "$app"
    fi
  done <<EOF
$(apps_with_bundle_id "$APPS_DIR")
EOF
}

# --- Staged, user-applied updates (rebuildup/hoxay#1606) ---------------
# Same consent contract as pc-setup: stage freely, apply/rollback only
# with explicit consent (--apply is itself the consent; direct
# install/rollback runs need --allow-restart or HOXAY_ALLOW_RESTART=1).

restart_consent_granted() { # $1 = script-local allow_restart flag
  [[ "$1" == "1" || "${HOXAY_ALLOW_RESTART:-}" == "1" ]]
}

# HOXAY_LIFECYCLE_ISOLATED=1 marks contract-test / isolated-verification
# runs: Launch Services registration, the user's herdr session and any
# shared plugin state must stay untouched (rebuildup/hoxay#1606).
isolated_install() {
  [[ "${HOXAY_LIFECYCLE_ISOLATED:-}" == "1" ]]
}

# True when the caller redirected the lifecycle state or apps dir away
# from the canonical per-user locations (contract tests, isolated
# verification, a second managed install). Operations that key on the
# machine-wide single-install assumption — the global Launch Services
# sweep, bundle-id-scoped quits — must not run under an override or
# they can touch a different managed install (rebuildup/hoxay#1691).
custom_lifecycle_dirs() {
  [[ -n "${HOXAY_STATE_DIR:-}" || -n "${HOXAY_APPS_DIR:-}" \
    || -n "${HERDR_T3_STATE_DIR:-}" || -n "${HERDR_T3_APPS_DIR:-}" ]]
}

# Converge the pinned hoxay-plugins set after a successful activate
# (rebuildup/hoxay#1675, ported from pc-setup#511): best-effort — a
# plugin or remote-machine failure must never roll back a successful
# app install, so every outcome but usage errors only logs. Skipped
# under HOXAY_LIFECYCLE_ISOLATED so contract tests never touch the
# user's real herdr plugin state (#1606); HOXAY_PLUGIN_SET overrides
# the script path for tests and external adapters.
converge_plugins() {
  isolated_install && return 0
  local plugin_set="${HOXAY_PLUGIN_SET:-$LIFECYCLE_DIR/plugins/pluginSet.sh}"
  if [[ -x "$plugin_set" ]]; then
    "$plugin_set" --all \
      || log "WARN: plugin converge incomplete — run $plugin_set --all"
  else
    log "WARN: pluginSet.sh missing — plugins not converged"
  fi
}

# True when pid $1's argv[0] is exactly the executable path $2 (or that
# path plus arguments). `pgrep -f`/`pkill -f` treat the pattern as a
# regex over the whole argument list, so a process that merely mentions
# the exe path (an editor, a log tail, a shell quoting it) would match
# and could be signalled — ownership must be confirmed on the executable
# identity immediately before any signal is sent
# (rebuildup/pc-setup#570 audit, ported for rebuildup/hoxay#1666).
pid_runs_exe() { # $1 = pid, $2 = executable path
  local cmdline
  [[ "$1" =~ ^[0-9]+$ ]] || return 1
  cmdline="$(ps -o command= -p "$1" 2>/dev/null | head -n1)"
  [[ -n "$cmdline" ]] || return 1
  [[ "$cmdline" == "$2" || "$cmdline" == "$2 "* ]]
}

# Signal-grade executable identity: exact argv[0] match OR the
# kernel-resolved executable path. pid_runs_exe alone cannot see
# relative-path launches (`./hoxay`, PATH-resolved, `exec -a` wrappers)
# whose argv[0] never equals the absolute managed path — managed_exe_pids
# finds them via procpath_exe_pids, so the pre-signal re-verification
# must accept the same identity or the process is detected but never
# signalled (rebuildup/hoxay#1692).
pid_is_exe() { # $1 = pid, $2 = executable path
  pid_runs_exe "$1" "$2" && return 0
  local p phys
  [[ "$1" =~ ^[0-9]+$ ]] || return 1
  p="$(proc_exe_path "$1")"
  [[ -n "$p" ]] || return 1
  phys="$(physical_path "$2")" || return 1
  [[ "$p" == "$phys" ]]
}

# Print the pid of the nearest ancestor process whose command path
# equals $1, or nothing. `update.sh --apply` always runs as a descendant
# of the app it is asked to replace, and macOS pgrep/pkill cannot see
# the caller's own ancestor chain — so the running app is invisible to
# every pgrep-based probe and a GUI "Update & restart" would report
# success without ever quitting or relaunching it
# (rebuildup/pc-setup#573/#574, ported for rebuildup/hoxay#1666). `ps`
# does see ancestors, so the parent chain is walked explicitly.
ancestor_pid_of_exe() { # $1 = executable path
  local pid="$PPID" ppid cmdline
  while [[ "$pid" =~ ^[0-9]+$ && "$pid" -gt 1 ]]; do
    # `command` carries argv[0] whole (`comm` truncates to ~16 chars);
    # match it as a prefix so appended arguments still compare equal.
    cmdline="$(ps -o command= -p "$pid" 2>/dev/null | head -n1)"
    if [[ "$cmdline" == "$1" || "$cmdline" == "$1 "* ]]; then
      printf '%s\n' "$pid"
      return 0
    fi
    ppid="$(ps -o ppid= -p "$pid" 2>/dev/null | tr -d '[:space:]')"
    [[ "$ppid" =~ ^[0-9]+$ && "$ppid" -gt 0 && "$ppid" != "$pid" ]] || break
    pid="$ppid"
  done
  return 1
}

# Kernel-resolved executable path for $1 — the proc_pidpath(3)
# equivalent via lsof's txt entries (the executable is the first one).
# Unlike argv[0] (`ps command=`) or `ps comm` — a <=16-char truncation
# of the *invoked* path where "./hoxay" stays relative — this is the
# real vnode path and is immune to relative launches, PATH resolution
# and `exec -a` argv[0] masking (rebuildup/hoxay#1692).
proc_exe_path() { # $1 = pid -> resolved executable path or nothing
  lsof -a -p "$1" -d txt -Fn 2>/dev/null | sed -n 's|^n||p' | head -n1
}

# Symlink-resolved physical form of an existing path, matching what
# proc_pidpath/lsof report (e.g. /var -> /private/var on macOS).
physical_path() { # $1 = path
  local d
  d="$(cd "$(dirname "$1")" 2>/dev/null && pwd -P)" || return 1
  printf '%s/%s\n' "$d" "$(basename "$1")"
}

# Pids whose kernel-resolved executable path is $1. `ps comm` supplies a
# cheap pre-filter only: absolute-path invocations leave a path prefix
# of comm, relative/PATH/argv[0]-masked ones reduce to the basename —
# the filter is deliberately loose because proc_exe_path is
# authoritative; false positives only cost one lsof call.
procpath_exe_pids() { # $1 = executable path
  local exe_phys comm c cb base _pid
  exe_phys="$(physical_path "$1")" || return 0
  base="$(basename "$exe_phys")"
  ps -axo pid=,comm= 2>/dev/null | while read -r _pid comm; do
    comm="${comm%"${comm##*[![:space:]]}"}"
    c="${comm#./}"
    cb="${c##*/}"
    if [[ "$exe_phys" == "$comm"* || "$cb" == "$base" || "$base" == "$cb"* || "$cb" == "$base"* ]]; then
      [[ "$(proc_exe_path "$_pid")" == "$exe_phys" ]] && printf '%s\n' "$_pid"
    fi
  done
}

# Print every pid actually executing the managed exe path $1 — pgrep
# candidates verified by exact argv[0] identity, plus the ancestor walk
# (pgrep cannot see ancestors) and the proc-path fallback for
# argv[0]-invisible launches. This is the only pid set lifecycle code
# may signal or count as "the app is running".
managed_exe_pids() { # $1 = executable path
  {
    local pid anc pgrep_out
    # pgrep exits 1 on no match — an empty candidate set, not a failure.
    if pgrep_out="$(pgrep -f "$1" 2>/dev/null)"; then
      # shellcheck disable=SC2086 # pid list is intentionally word-split
      for pid in $pgrep_out; do
        if pid_runs_exe "$pid" "$1"; then
          printf '%s\n' "$pid"
        fi
      done
    fi
    if anc="$(ancestor_pid_of_exe "$1")"; then
      [[ -n "$anc" ]] && printf '%s\n' "$anc"
    fi
    procpath_exe_pids "$1"
  } | sort -un
  # Always succeed: callers capture this in $( ) under `set -e`, where a
  # nonzero status would abort the whole lifecycle script.
  return 0
}

# Print the commit an executable reports (`<exe> --version` JSON
# `commit` field — the cpui binary does; other backends print nothing
# and the caller decides whether that is acceptable). Prints nothing
# for a missing/non-executable path or an exe that does not answer.
exe_reported_commit() { # $1 = executable path
  local exe="$1" out version_out
  [[ -n "$exe" && -x "$exe" ]] || return 0
  out=""
  if version_out="$("$exe" --version 2>/dev/null)"; then
    out="$(printf '%s' "$version_out" | head -c 4096)"
  fi
  printf '%s' "$out" | sed -n 's/.*"commit"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n1
}

# Print the commit the installed managed app reports — same probe as
# exe_reported_commit but tied to the managed install's current_app
# marker AND gated on a live process actually running that exe, so a
# dead relaunch cannot pass vacuously. $1 = state dir.
#
# Honest limit: `--version` is executed on the on-disk binary, so it is
# a launch-adapter substitute for the running process's own identity —
# it proves the installed artifact reports the expected commit while a
# verified-live pid exists on that exe path, not that a specific pid's
# in-memory build matches (rebuildup/pc-setup#570 re-audit).
managed_running_commit() {
  local app exe
  app=""
  if [[ -f "$1/current_app" ]]; then
    app="$(head -n1 "$1/current_app")"
  fi
  [[ -n "$app" && -d "$app" ]] || return 0
  exe="$(app_executable_path "$app")"
  [[ -n "$exe" && -x "$exe" ]] || return 0
  [[ -n "$(managed_exe_pids "$exe")" ]] || return 0
  exe_reported_commit "$exe"
}

# True when release name $2 is referenced by the state dir's
# current/previous pointers or the pending marker — i.e. replacing its
# payload could destroy a selection the lifecycle must preserve.
release_is_selected() { # $1 = state dir, $2 = release name
  local state="$1" name="$2" f v
  for f in current previous; do
    if [[ -f "$state/$f" && "$(head -n1 "$state/$f")" == "$name" ]]; then
      return 0
    fi
  done
  if [[ -f "$state/pending" ]]; then
    v="$(sed -n 's/^name=//p' "$state/pending" | head -n1)"
    [[ "$v" == "$name" ]] && return 0
  fi
  return 1
}

running_managed_apps() {
  local app exe
  while IFS= read -r app; do
    if [[ -z "$app" ]]; then
      continue
    fi
    exe="$(app_executable_path "$app")"
    [[ -n "$exe" ]] || continue
    if [[ -n "$(managed_exe_pids "$exe")" ]]; then
      printf '%s\n' "$app"
    fi
  done <<EOF
$(apps_with_bundle_id "$APPS_DIR")
EOF
}

require_restart_consent() { # $1 = allow_restart flag
  local running
  running="$(running_managed_apps)"
  [[ -n "$running" ]] || return 0
  restart_consent_granted "$1" && return 0
  printf '%s\n' "$running" >&2
  die "hoxay is running; refusing to quit or replace it without consent. Stage the update with 'update.sh' and apply it with 'update.sh --apply', or re-run with --allow-restart to consent explicitly."
}

# Copy an app bundle into the apps dir via a verified sibling staging
# dir. The published artifact is already product-normalized
# (hoxay.app); a CPUI-bundle-id payload is normalized + ad-hoc
# re-signed the way pc-setup's stage_app does, so bundles staged by
# either lifecycle converge on the same on-disk shape.
stage_app() { # $1 = source .app, $2 = destination .app
  local src="$1" dst="$2"
  [[ -d "$src" ]] || die "source app missing: $src"
  if [[ -e "$dst" ]]; then
    local existing_id
    existing_id="$(bundle_id_of "$dst")"
    is_managed_bundle_id "$existing_id" \
      || die "refusing to overwrite unrelated app at $dst (bundle id: ${existing_id:-unknown})"
  fi
  local staging="$dst.staging-$$"
  rm -rf "$staging"
  ditto "$src" "$staging" || { rm -rf "$staging"; die "ditto failed staging $src"; }
  if [[ "$(bundle_id_of "$staging")" == "$CPUI_BUNDLE_ID" ]]; then
    # Published artifacts arrive already product-normalized (exe +
    # plist names are hoxay; only the .cpui bundle id remains).
    # pc-setup-built cpui checkouts still carry hoxay-cpui — normalize
    # those the way pc-setup's stage_app does.
    if [[ -e "$staging/Contents/MacOS/hoxay-cpui" ]]; then
      mv "$staging/Contents/MacOS/hoxay-cpui" "$staging/Contents/MacOS/hoxay"
    fi
    /usr/libexec/PlistBuddy \
      -c "Set CFBundleExecutable hoxay" \
      -c "Set CFBundleName hoxay" \
      -c "Set CFBundleDisplayName hoxay" \
      "$staging/Contents/Info.plist"
    codesign --force --deep --sign - "$staging" >/dev/null 2>&1 \
      || log "warn: ad-hoc codesign failed for $staging"
  fi
  [[ -x "$(app_executable_path "$staging")" ]] || { rm -rf "$staging"; die "staged app has no executable: $staging"; }
  # Swap via rename, never rm-then-move: the previous bundle is parked
  # beside the destination first and restored if the staged rename
  # fails, so a failed swap cannot leave the apps dir empty. These run
  # with `set -e` suspended inside update.sh's apply subshell, so every
  # step is explicit (rebuildup/pc-setup#570/#581 contract, ported for
  # rebuildup/hoxay#1666).
  local backup=""
  if [[ -e "$dst" ]]; then
    backup="$dst.replaced-$$"
    rm -rf "$backup"
    mv "$dst" "$backup" \
      || { rm -rf "$staging"; die "cannot preserve existing app at $dst"; }
  fi
  if ! mv "$staging" "$dst"; then
    if [[ -n "$backup" && -d "$backup" ]]; then
      if mv "$backup" "$dst"; then
        rm -rf "$staging"
        die "failed to swap staged app into $dst; previous install restored"
      fi
      # Double failure: keep the parked previous bundle — it is the only
      # recoverable copy — and report the manual recovery path instead
      # of claiming a restore that did not happen (pc-setup#581).
      rm -rf "$staging"
      die "failed to swap staged app into $dst AND restore failed; previous bundle preserved at $backup — recover with: mv '$backup' '$dst'"
    fi
    rm -rf "$staging"
    die "failed to swap staged app into $dst"
  fi
  [[ -z "$backup" ]] || rm -rf "$backup"
}

# Activate a release payload: quit the running managed app (caller must
# have established consent), stage into the apps dir, flip the
# current/previous pointers, prune stale releases. Uses the caller's
# STATE_DIR/APPS_DIR/CURRENT_FILE/APP_FILE/INSTALLED_FILE globals.
activate_hoxay_app() { # $1 = name, $2 = payload .app, $3 = commit, $4 = flavor
  local name="$1" src="$2" commit="$3" flavor="$4"
  local built dst prev_current
  built="$src"
  is_managed_bundle_id "$(bundle_id_of "$built")" \
    || die "payload app has unexpected bundle id: $(bundle_id_of "$built")"
  dst="$APPS_DIR/$(staged_app_name "$built")"
  quit_running_apps
  # Fail closed before replacing anything: every managed exe path must be
  # confirmed stopped. quit_running_app already dies per-app, but a
  # process that re-spawned or was missed by the per-app probe must not
  # reach the swap — the relaunch would then activate the stale instance
  # and the user would silently stay on the old version
  # (rebuildup/pc-setup#570 audit, ported for #1666).
  if [[ -n "$(running_managed_apps)" ]]; then
    die "a managed hoxay process is still running after quit; refusing to replace the install"
  fi
  stage_app "$built" "$dst"
  register_active_app "$dst"
  if ! isolated_install && [[ -x "$LSREGISTER" ]]; then
    "$LSREGISTER" -u "$built" >/dev/null 2>&1 || log "warn: lsregister -u failed for $built"
  fi

  prev_current=""
  [[ -f "$CURRENT_FILE" ]] && prev_current="$(cat "$CURRENT_FILE")"
  # These writes run inside update.sh's apply subshell where `set -e`
  # is suspended — every one is explicitly fail-closed so a partial
  # pointer write can never be reported as a successful apply
  # (rebuildup/pc-setup#570 re-audit).
  printf '%s\n' "$name" > "$CURRENT_FILE" \
    || die "failed to write $CURRENT_FILE"
  printf '%s\n' "$dst" > "$APP_FILE" \
    || die "failed to write $APP_FILE"
  printf '%s\n%s\n' "$name" "$commit" > "$INSTALLED_FILE" \
    || die "failed to write $INSTALLED_FILE"
  printf '%s\n' "$flavor" > "$STATE_DIR/flavor" \
    || die "failed to write $STATE_DIR/flavor"
  rm -f "$STATE_DIR/pending" \
    || die "failed to clear $STATE_DIR/pending"
  log "installed $name ($commit, $flavor) -> $dst"

  if [[ -n "$prev_current" && "$prev_current" != "$name" ]]; then
    printf '%s\n' "$prev_current" > "$STATE_DIR/previous" \
      || die "failed to write $STATE_DIR/previous"
  fi
  prune_hoxay_releases "$STATE_DIR"
  converge_plugins
}

prune_hoxay_releases() { # $1 = state dir — keep current + previous only
  local state_dir_path="$1" current previous dir name
  current=""; previous=""
  [[ -f "$state_dir_path/current" ]] && current="$(cat "$state_dir_path/current")"
  [[ -f "$state_dir_path/previous" ]] && previous="$(cat "$state_dir_path/previous")"
  for dir in "$state_dir_path"/releases/*/; do
    [[ -d "$dir" ]] || continue
    name="$(basename "$dir")"
    [[ "$name" == "$current" || "$name" == "$previous" ]] && continue
    rm -rf "$dir" || { log "warn: failed to prune stale release $name"; continue; }
    log "pruned stale release $name"
  done
}

# Print the .app a release name resolves to (empty when none). Artifact
# payloads staged by this lifecycle live at releases/<name>/artifact/;
# pc-setup-managed releases are source checkouts whose build output is
# discovered the same way pc-setup's built_app_of does, so rollback
# across the lifecycle boundary still works.
release_app_of() { # $1 = state dir, $2 = release name
  local state_dir_path="$1" name="$2" dir="$1/releases/$2" app arch_dir outdir
  app="$dir/artifact/hoxay.app"
  [[ -d "$app" ]] && { printf '%s' "$app"; return 0; }
  app="$dir/artifact/herdr-t3.app"
  [[ -d "$app" ]] && { printf '%s' "$app"; return 0; }

  case "$(uname -m)" in
    arm64) arch_dir="mac-arm64" ;;
    x86_64) arch_dir="mac" ;;
    *) arch_dir="" ;;
  esac
  for outdir in "$dir/release.noindex" "$dir/release"; do
    if [[ -n "$arch_dir" && -d "$outdir/$arch_dir" ]]; then
      local candidate
      for candidate in "$outdir/$arch_dir"/*.app; do
        [[ -d "$candidate" ]] && { printf '%s' "$candidate"; return 0; }
      done
    fi
    app="$(find "$outdir" -maxdepth 2 -name '*.app' -type d 2>/dev/null | sort | head -1)"
    [[ -n "$app" ]] && { printf '%s' "$app"; return 0; }
  done
  for outdir in "$dir/native-dist.noindex" "$dir/native-dist"; do
    for app in "$outdir/hoxay.app" "$outdir/hoxay-cpui.app" "$outdir/herdr-t3.app"; do
      [[ -d "$app" ]] && { printf '%s' "$app"; return 0; }
    done
  done
}

# ------------------------- release artifact feed ------------------------
#
# Stage a published release artifact: resolve the newest stable tag (or
# an explicit one), fetch the release manifest for the commit + asset
# sha256, download the platform zip and verify it, then extract into
# releases/<name>/artifact/. Nothing running or installed is touched —
# callers decide whether the payload becomes `pending` or is activated.

is_stable_tag() { # $1 = tag — vX.Y.Z only, no prerelease suffixes
  [[ "$1" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]
}

platform_asset() { # -> hoxay-<platform>.zip for this machine
  case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) printf 'hoxay-macos-arm64.zip' ;;
    Darwin-x86_64) printf 'hoxay-macos-x64.zip' ;;
    *) die "no release artifact for $(uname -s)-$(uname -m)" ;;
  esac
}

# Print the newest stable release tag (empty on failure).
latest_release_tag() {
  curl -fsSL --max-time 30 \
    -H "Accept: application/vnd.github+json" \
    -H "User-Agent: hoxay" \
    "$RELEASES_API" 2>/dev/null \
    | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' \
    | head -1
}

resolve_tag() { # $1 = explicit tag (may be empty)
  local tag="${1:-}"
  if [[ -z "$tag" ]]; then
    tag="$(latest_release_tag)"
    [[ -n "$tag" ]] || die "could not resolve the latest stable release"
  fi
  is_stable_tag "$tag" || die "not a stable release tag: $tag"
  printf '%s' "$tag"
}

# First "key": "value" string field in a flat JSON object region.
json_field() { # $1 = file, $2 = key — first match wins
  sed -n "s/.*\"$2\"[[:space:]]*:[[:space:]]*\"\([^\"]*\)\".*/\1/p" "$1" | head -1
}

# sha256 of the manifest asset entry named $2.
manifest_asset_sha() { # $1 = manifest file, $2 = asset file name
  awk -v target="$2" '
    /"file"[[:space:]]*:/ {
      file=$0
      sub(/.*"file"[[:space:]]*:[[:space:]]*"/, "", file)
      sub(/".*/, "", file)
    }
    /"sha256"[[:space:]]*:/ {
      sha=$0
      sub(/.*"sha256"[[:space:]]*:[[:space:]]*"/, "", sha)
      sub(/".*/, "", sha)
      if (file == target) { print sha; exit }
    }
  ' "$1"
}

# Download + verify + extract the platform artifact for $1 (tag) into
# $2/state_dir/releases/<tag>/artifact/. Sets RELEASE_COMMIT for the
# caller (pending/installed markers record it).
fetch_release_artifact() { # $1 = tag, $2 = state dir
  local tag="$1" state="$2" dest asset tmp work manifest commit sha
  asset="$(platform_asset)"
  dest="$state/releases/$tag"
  work="$(mktemp -d "${TMPDIR:-/tmp}/hoxay-release-XXXXXX")"

  manifest="$work/manifest.json"
  curl -fsSL --max-time 60 -H "User-Agent: hoxay" \
    "$RELEASE_DL_BASE/$tag/$RELEASE_MANIFEST" -o "$manifest" \
    || die "release manifest not found for $tag (predates artifact releases?)"
  commit="$(json_field "$manifest" commit)"
  [[ -n "$commit" ]] || die "release manifest for $tag has no commit"

  # Idempotent re-stage: when the release is already fetched and the
  # recorded commit matches the manifest, keep the existing payload —
  # re-downloading would `rm -rf` a release dir that may be the
  # currently selected one (same-current-ref non-destructive contract,
  # pc-setup#589 parity for rebuildup/hoxay#1666).
  if [[ -f "$dest/commit" && "$(cat "$dest/commit")" == "$commit" \
        && -n "$(release_app_of "$state" "$tag")" ]]; then
    log "release $tag already fetched at $commit; keeping existing payload"
    rm -rf "$work"
    RELEASE_COMMIT="$commit"
    return 0
  fi

  # A recorded commit that disagrees with the manifest means the fetched
  # payload is not what this tag now resolves to. When the tag is the
  # currently selected release, replacing dest/artifact would destroy
  # the payload the install may be running — refuse instead of deleting
  # (same-current-ref non-destructive contract, rebuildup/hoxay#1681
  # re-audit). The same refusal applies when a selected artifact's
  # identity cannot be confirmed at all — a missing commit record must
  # not let the fetch fall through to `rm -rf` (rebuildup/hoxay#1703).
  # Source-checkout layouts carry no artifact/ dir, so their migration
  # path is unaffected; unselected stale dirs may still be replaced.
  if release_is_selected "$state" "$tag" && [[ -d "$dest/artifact" ]]; then
    local recorded=""
    [[ -f "$dest/commit" ]] && recorded="$(head -n1 "$dest/commit")"
    if [[ "$recorded" != "$commit" ]]; then
      die "refusing to replace selected release $tag: recorded commit '${recorded:-none}' != manifest $commit"
    fi
  fi

  sha="$(manifest_asset_sha "$manifest" "$asset")"
  [[ -n "$sha" ]] || die "release $tag ships no artifact for this platform ($asset)"

  tmp="$work/$asset"
  curl -fsSL --max-time 600 -H "User-Agent: hoxay" \
    "$RELEASE_DL_BASE/$tag/$asset" -o "$tmp" \
    || die "download failed: $asset"
  local actual
  actual="$(shasum -a 256 "$tmp" | awk '{print $1}')"
  [[ "$actual" == "$sha" ]] || die "checksum mismatch for $asset"

  rm -rf "$dest/artifact"
  mkdir -p "$dest/artifact"
  ditto -x -k "$tmp" "$dest/artifact" || die "extract failed: $asset"
  local app
  app="$(release_app_of "$state" "$tag")"
  [[ -n "$app" ]] || die "artifact for $tag contains no .app"
  rm -rf "$work"
  printf '%s\n' "$commit" > "$dest/commit"
  # RELEASE_COMMIT is the function's output channel for callers.
  # shellcheck disable=SC2034
  RELEASE_COMMIT="$commit"
}
