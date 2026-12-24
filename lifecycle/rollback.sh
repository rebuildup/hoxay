#!/usr/bin/env bash
# Roll back the stable hoxay app to the previously selected release.
# Flips the pointers AND re-stages the previous .app into ~/Applications,
# so the next launch (Finder/Spotlight/Dock/open -a) runs the old build.
#
# Works for payloads staged by this lifecycle (artifacts) and for
# pc-setup-managed checkouts, so rollback survives the managed ->
# standalone migration (rebuildup/hoxay#1666).
#
# Quitting a running app is the user's explicit choice only
# (rebuildup/hoxay#1606): while a managed app is running this script
# refuses unless --allow-restart (or HOXAY_ALLOW_RESTART=1) consents.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=lifecycle/state.sh
. "$HERE/state.sh"

allow_restart=0
for arg in "$@"; do
  case "$arg" in
    --allow-restart) allow_restart=1 ;;
    *) die "unknown argument: $arg" ;;
  esac
done

migrate_legacy_state_dir
STATE_DIR="$(state_dir)"
APPS_DIR="$(apps_dir)"
CURRENT_FILE="$STATE_DIR/current"
PREV_FILE="$STATE_DIR/previous"
APP_FILE="$STATE_DIR/current_app"
INSTALLED_FILE="$STATE_DIR/installed"
ensure_never_index "$STATE_DIR"

[[ -f "$PREV_FILE" ]] || die "no previous release recorded"
prev="$(cat "$PREV_FILE")"
built="$(release_app_of "$STATE_DIR" "$prev")"
[[ -n "$built" ]] || die "previous release $prev has no app payload"

dst="$APPS_DIR/$(staged_app_name "$built")"
if [[ -e "$dst" ]]; then
  existing_id="$(bundle_id_of "$dst")"
  is_managed_bundle_id "$existing_id" || die "refusing to overwrite unrelated app at $dst"
fi
require_restart_consent "$allow_restart"
quit_running_apps

stage_app "$built" "$dst"
register_active_app "$dst"

commit="unknown"
release_dir="$STATE_DIR/releases/$prev"
if [[ -f "$release_dir/commit" ]]; then
  commit="$(cat "$release_dir/commit")"
elif [[ -d "$release_dir/.git" ]]; then
  commit="$(git -C "$release_dir" rev-parse HEAD 2>/dev/null || printf 'unknown')"
fi
# The release we are leaving becomes the new rollback target, so a
# second rollback returns to it instead of re-staging the same release.
if [[ -f "$CURRENT_FILE" ]]; then
  printf '%s\n' "$(cat "$CURRENT_FILE")" > "$PREV_FILE"
fi
printf '%s\n' "$prev" > "$CURRENT_FILE"
printf '%s\n' "$dst" > "$APP_FILE"
printf '%s\n%s\n' "$prev" "$commit" > "$INSTALLED_FILE"
log "rolled back to $prev -> $dst; relaunch the app to apply"
