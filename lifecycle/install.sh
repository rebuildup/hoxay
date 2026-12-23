#!/usr/bin/env bash
# hoxay install — artifact-based, no toolchain required (macOS).
#
# Downloads a published release artifact (hoxay-macos-*.zip), verifies
# its sha256 against the release manifest, extracts it into the managed
# state dir and stages hoxay.app into ~/Applications. This is the
# product-owned install path (rebuildup/hoxay#1666): it replaces the
# pc-setup source-build lifecycle for standalone machines while keeping
# the same state markers, so existing managed installs migrate by
# simply running this once.
#
# Usage: install.sh [tag] [--allow-restart]
#   tag: a stable vX.Y.Z release tag (default: newest stable release).
#   --allow-restart (or HOXAY_ALLOW_RESTART=1): consent to quit and
#   replace a running managed app. Without it, activating while hoxay
#   is running is refused — same contract as pc-setup's install.sh.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=lifecycle/state.sh
. "$HERE/state.sh"

allow_restart=0
tag_arg=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --allow-restart) allow_restart=1; shift ;;
    *) [[ -z "$tag_arg" ]] || die "unexpected argument: $1"
       tag_arg="$1"; shift ;;
  esac
done

migrate_legacy_state_dir
STATE_DIR="$(state_dir)"
APPS_DIR="$(apps_dir)"
CURRENT_FILE="$STATE_DIR/current"
APP_FILE="$STATE_DIR/current_app"
INSTALLED_FILE="$STATE_DIR/installed"
mkdir -p "$STATE_DIR/releases" "$STATE_DIR/logs" "$APPS_DIR"
ensure_never_index "$STATE_DIR"

tag="$(resolve_tag "$tag_arg")"
name="$(printf '%s' "$tag" | tr '/:' '__')"
log "fetching $tag"
fetch_release_artifact "$tag" "$STATE_DIR"
commit="${RELEASE_COMMIT:-unknown}"
app="$(release_app_of "$STATE_DIR" "$name")"
[[ -n "$app" ]] || die "no app payload under $STATE_DIR/releases/$name"

require_restart_consent "$allow_restart"
activate_hoxay_app "$name" "$app" "$commit" "cpui"
log "done — start hoxay from ~/Applications or 'open -a hoxay'"
