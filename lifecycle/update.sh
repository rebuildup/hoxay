#!/usr/bin/env bash
# Update the stable hoxay install — staged, then user-applied
# (rebuildup/hoxay#1606, artifact-based per rebuildup/hoxay#1666).
#
# The user's everyday app must stay independent of development and
# automation: a new release artifact is downloaded, verified and staged
# quietly in the background, and the running app is only quit,
# replaced and relaunched when the user explicitly chooses
# "update & restart".
#
#   update.sh [tag]          stage: download + verify the release
#                            artifact into the state dir and record it
#                            as pending. Never quits the running app,
#                            never touches the apps dir or the
#                            current/previous pointers.
#   update.sh --apply [tag]  apply: perform the pending staged update —
#                            quit the running app, stage the new
#                            .app into the apps dir, flip
#                            current/previous (rollback stays available
#                            via rollback.sh) and relaunch the app if
#                            it was running. `--apply` IS the explicit
#                            user consent; passing a tag stages that
#                            release first.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=lifecycle/state.sh
. "$HERE/state.sh"

apply=0
forward_args=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --apply) apply=1; shift ;;
    *) forward_args+=("$1"); shift ;;
  esac
done

migrate_legacy_state_dir
STATE_DIR="$(state_dir)"
APPS_DIR="$(apps_dir)"
CURRENT_FILE="$STATE_DIR/current"
APP_FILE="$STATE_DIR/current_app"
INSTALLED_FILE="$STATE_DIR/installed"
PENDING_FILE="$STATE_DIR/pending"
mkdir -p "$STATE_DIR/releases" "$STATE_DIR/logs"
ensure_never_index "$STATE_DIR"

stage_release() { # $1 = explicit tag (may be empty)
  local tag
  tag="$(resolve_tag "$1")"
  local name
  name="$(printf '%s' "$tag" | tr '/:' '__')"
  log "fetching $tag"
  fetch_release_artifact "$tag" "$STATE_DIR"
  local commit="${RELEASE_COMMIT:-unknown}"
  local app
  app="$(release_app_of "$STATE_DIR" "$name")"
  [[ -n "$app" ]] || die "no app payload under $STATE_DIR/releases/$name"
  {
    printf 'name=%s\n' "$name"
    printf 'commit=%s\n' "$commit"
    printf 'flavor=%s\n' "cpui"
  } > "$PENDING_FILE"
  log "staged $name ($commit) -> $STATE_DIR/releases/$name"
}

if [[ "$apply" == "1" ]]; then
  # An explicit tag re-stages first so `--apply vX.Y.Z` is a one-shot
  # "update & restart to this release".
  if [[ ${#forward_args[@]} -gt 0 ]]; then
    stage_release "${forward_args[0]}"
  fi
  [[ -f "$PENDING_FILE" ]] || die "no staged update; run 'update.sh [tag]' first"

  pending_name="" pending_commit="" pending_flavor=""
  while IFS='=' read -r key value; do
    case "$key" in
      name) pending_name="$value" ;;
      commit) pending_commit="$value" ;;
      flavor) pending_flavor="$value" ;;
    esac
  done < "$PENDING_FILE"
  [[ -n "$pending_name" && -n "$pending_flavor" ]] \
    || die "pending marker is malformed: $PENDING_FILE"
  pending_commit="${pending_commit:-unknown}"

  release_dir="$STATE_DIR/releases/$pending_name"
  [[ -d "$release_dir" ]] || die "pending release dir missing: $release_dir"

  # Remember whether the user had the app open: --apply restarts it
  # only in that case ("update & restart", never a surprise launch).
  local_was_running=0
  [[ -n "$(running_managed_apps)" ]] && local_was_running=1

  app="$(release_app_of "$STATE_DIR" "$pending_name")"
  [[ -n "$app" ]] || die "pending release $pending_name has no app payload"
  # --apply is the explicit consent to quit and replace the running app.
  activate_hoxay_app "$pending_name" "$app" "$pending_commit" "$pending_flavor"

  if [[ "$local_was_running" == "1" ]]; then
    open "$APPS_DIR/$(staged_app_name "$app")" \
      || log "WARN: relaunch failed; start hoxay manually"
  fi
  rollback_hint="$HERE/rollback.sh"
  [[ "$local_was_running" == "1" ]] && rollback_hint="$rollback_hint --allow-restart"
  log "applied $pending_name; roll back with: $rollback_hint"
  exit 0
fi

# Stage only: download, verify and record the target release. The
# running app, the apps dir and the current/previous pointers are
# untouched, so this is safe to run while hoxay is in use — and safe
# for agents and dev scripts to run without any special consent.
stage_release "${forward_args[0]:-}"
[[ -f "$PENDING_FILE" ]] || die "stage finished but no pending marker at $PENDING_FILE"
staged_name="$(sed -n 's/^name=//p' "$PENDING_FILE" | head -1)"
log "staged ${staged_name:-update} — hoxay was not touched"
log "when you are ready: $HERE/update.sh --apply"
