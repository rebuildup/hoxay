#!/usr/bin/env bash
# Capture the REAL GPUI product window (`herdr-ui`) as pixels for
# visual-parity evidence against the Electron captures
# (scripts/evidence/capture.ts). Program parent: issue #801, this leg
# is #802.
#
#   isolated herdr session (same fixture as scripts/electron/ui.sh)
#     -> cargo build -p herdr-ui -> herdr-ui (real window, 1440x900)
#     -> raise/verify frontmost -> screencapture -R region -> PNG
#
# Why OS-level capture: gpui's headless TestAppContext `draw` is a
# no-op and there is no in-app screenshot command, so pixels only exist
# on a real presented window. GPUI stops issuing draw callbacks while
# the window is occluded/offscreen, so the raise step is part of the
# contract, not best-effort.
#
# Usage: scripts/gpui/capture.sh [outDir]
#   outDir default: docs/design/evidence/gpui
#   env: UI_SESSION (default ht3gpui — the dedicated fixture session),
#        HERDR_SOCKET (optional: reuse a running isolated session; must
#        resolve under sessions/<UI_SESSION>/ or the run refuses),
#        GPUI_SETTLE_MS (default 4000 — frames + first paint),
#        UI_BUDGET_RUN / UI_LEASE_FILE (watchdog/lease, same as
#        ui-electron.sh).
#
# Initial scope (per #802): fixture initial state only — one dark-theme
# shot plus an optional second shot after GPUI_SETTLE_MS. Arbitrary
# state transitions wait for the native-parity transport
# (docs/design/parity/native-plan.md §4.1). Theme switching needs a
# settings write; not wired yet — documented gap.
set -euo pipefail
REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

OUT="${1:-docs/design/evidence/gpui}"
SESSION="${UI_SESSION:-ht3gpui}"
SOCK="${HERDR_SOCKET:-$HOME/.config/herdr/sessions/$SESSION/herdr.sock}"
SETTLE_MS="${GPUI_SETTLE_MS:-4000}"

# --- isolation guard (verify-guard equivalent) -------------------------
# The fixture session is dedicated; pointing at the maintainer's live
# session is the failure mode this refuses. HERDR_SOCKET is honored
# only when it resolves inside the named isolated session's socket dir.
case "$SOCK" in
  *"/sessions/$SESSION/"*) ;;
  *)
    echo "capture-gpui: HERDR_SOCKET '$SOCK' is not the isolated session '$SESSION'" >&2
    echo "capture-gpui: use the default socket or set UI_SESSION to the session that owns it" >&2
    exit 1
    ;;
esac
command -v screencapture >/dev/null || { echo "capture-gpui: screencapture missing (macOS only)" >&2; exit 1; }
command -v osascript >/dev/null || { echo "capture-gpui: osascript missing" >&2; exit 1; }
[[ "$(uname -s)" == "Darwin" ]] || { echo "capture-gpui: macOS leg only (Windows capture is B7)" >&2; exit 1; }

DIAG_DIR="$(mktemp -d -t gpui-capture-diag)"
PIDS_FILE="$DIAG_DIR/pids.txt"
: >"$PIDS_FILE"
ISO_STATE="$(mktemp -d -t gpui-capture-state)"
HERDR_LOG="$DIAG_DIR/herdr.log"
APP_LOG="$DIAG_DIR/herdr-ui.log"
WATCHDOG_LOG="$DIAG_DIR/watchdog.log"
HERDR_PID=""
APP_PID=""
WATCHDOG_PID=""

record_pid() { echo "$1 $2" >>"$PIDS_FILE"; }

cleanup() {
  local rc=0
  if [[ -n "$APP_PID" ]]; then kill "$APP_PID" 2>/dev/null || printf 'warn: could not stop app pid %s\n' "$APP_PID" >&2; fi
  if [[ -s "$PIDS_FILE" ]]; then
    if ! bun quality/harness/ui/reap-cli.ts --pids-file "$PIDS_FILE" >/dev/null 2>&1; then
      printf 'error: process reap failed for %s\n' "$PIDS_FILE" >&2
      rc=1
    fi
    # Reap only signals; a recorded pid that still lives is residue and
    # must fail the run rather than pass as a clean exit.
    while read -r rpid _label; do
      if [[ -n "$rpid" ]] && kill -0 "$rpid" 2>/dev/null; then
        printf 'error: residue pid %s still running after reap (%s)\n' "$rpid" "$PIDS_FILE" >&2
        rc=1
      fi
    done < "$PIDS_FILE"
  fi
  if [[ -n "$WATCHDOG_PID" ]]; then kill "$WATCHDOG_PID" 2>/dev/null || printf 'warn: could not stop watchdog pid %s\n' "$WATCHDOG_PID" >&2; fi
  rm -rf "$ISO_STATE"
  return "$rc"
}
trap 'rc=$?; if ! cleanup && [[ $rc -eq 0 ]]; then rc=1; fi; exit $rc' EXIT
fail() {
  echo "capture-gpui: $*" >&2
  echo "diagnostics kept at: $DIAG_DIR" >&2
  exit 1
}

LEASE_ARGS=()
[[ -n "${UI_LEASE_FILE:-}" ]] && LEASE_ARGS=(--lease-file "$UI_LEASE_FILE")
bun quality/harness/ui/watchdog-cli.ts \
  --budget-ms "${UI_BUDGET_RUN:-600000}" \
  --pids-file "$PIDS_FILE" \
  --diag-dir "$DIAG_DIR" \
  --label "capture-gpui $SESSION" \
  ${LEASE_ARGS[@]+"${LEASE_ARGS[@]}"} \
  --owner "${USER:-?}@$(hostname)" \
  --worktree "$REPO_ROOT" \
  --session "$SESSION" \
  >"$WATCHDOG_LOG" 2>&1 &
WATCHDOG_PID=$!
sleep 0.5
if ! kill -0 "$WATCHDOG_PID" 2>/dev/null; then
  cat "$WATCHDOG_LOG" >&2
  fail "watchdog/lease failed to start (see above)"
fi

# --- isolated herdr session (same fixture as ui-electron.sh) -----------
if [[ ! -S "$SOCK" ]]; then
  herdr --session "$SESSION" server >"$HERDR_LOG" 2>&1 &
  HERDR_PID=$!
  record_pid "$HERDR_PID" herdr-server
fi
for _ in $(seq 1 60); do
  [[ -S "$SOCK" ]] && break
  sleep 0.5
done
[[ -S "$SOCK" ]] || fail "herdr session socket did not appear: $SOCK"

# Deterministic fixture: two workspaces, scrollback-rich panes — the
# same seed scripts/electron/ui.sh installs so Electron and GPUI shots
# compare the same underlying state.
for ws in $(herdr --session "$SESSION" workspace list | python3 -c "import json,sys; [print(w['workspace_id']) for w in json.load(sys.stdin)['result']['workspaces']]"); do
  herdr --session "$SESSION" workspace close "$ws" >/dev/null
done

ws_a=$(herdr --session "$SESSION" workspace create --label ui-a --no-focus | python3 -c "import json,sys; d=json.load(sys.stdin)['result']; print(d['workspace']['workspace_id'], d['root_pane']['pane_id'])")
ws_b=$(herdr --session "$SESSION" workspace create --label ui-b --no-focus | python3 -c "import json,sys; d=json.load(sys.stdin)['result']; print(d['workspace']['workspace_id'], d['root_pane']['pane_id'])")
read -r id_a pane_a <<<"$ws_a"
read -r id_b pane_b <<<"$ws_b"

herdr --session "$SESSION" pane run "$pane_a" "seq 1 400; cat" >/dev/null
herdr --session "$SESSION" pane run "$pane_b" "seq 101 500; cat" >/dev/null

for p in "$pane_a" "$pane_b"; do
  for _ in $(seq 1 40); do
    max=$(herdr --session "$SESSION" pane get "$p" | python3 -c "import json,sys; print(json.load(sys.stdin)['result']['pane']['scroll']['max_offset_from_bottom'])")
    [[ "$max" -gt 300 ]] && break
    sleep 0.5
  done
  [[ "$max" -gt 300 ]] || fail "fixture pane $p did not accumulate scrollback (max=$max)"
done
echo "seeded session $SESSION: $id_a/$pane_a + $id_b/$pane_b (scrollback ready)"

# --- build + launch the real GPUI window --------------------------------
cargo build -p herdr-ui --quiet || fail "cargo build -p herdr-ui failed"
APP_BIN="$REPO_ROOT/target/debug/herdr-ui"
[[ -x "$APP_BIN" ]] || fail "herdr-ui not built: $APP_BIN"

# 1440x900 logical @ (40,40) matches the Electron harness viewport; on a
# Retina display screencapture yields the same 2880x1800 pixels the CDP
# captures produce at devicePixelRatio 2.
HERDR_SOCKET="$SOCK" \
XDG_STATE_HOME="$ISO_STATE" \
HERDR_T3_CONFIG_DIR="$ISO_STATE/herdr-t3-config" \
HERDR_UI_WINDOW_SIZE="1440x900" \
HERDR_UI_WINDOW_POSITION="40,40" \
"$APP_BIN" >"$APP_LOG" 2>&1 &
APP_PID=$!
record_pid "$APP_PID" herdr-ui

# Settle for frames + first paint, then verify the process is still
# alive before raising.
sleep "$(python3 -c "print($SETTLE_MS/1000)")"
kill -0 "$APP_PID" 2>/dev/null || fail "herdr-ui exited during settle; log: $APP_LOG"

osascript <<'OSA' || fail "could not raise herdr-ui window (Accessibility permission?)"
tell application "System Events"
  set procs to every process whose name is "herdr-ui"
  if (count of procs) is 0 then error "herdr-ui process not found"
  set frontmost of item 1 of procs to true
end tell
OSA
sleep 1

# Verify the window is actually on-screen before capturing; an
# offscreen/occluded window yields a stale or empty frame.
FRONTMOST="$(osascript -e 'tell application "System Events" to get name of first process whose frontmost is true' 2>/dev/null)" || FRONTMOST=""
[[ "$FRONTMOST" == "herdr-ui" ]] || echo "capture-gpui: warning — frontmost is '$FRONTMOST', not herdr-ui" >&2

mkdir -p "$OUT"
# Occlusion-proof capture (issue #809 r4): `-R` grabs whatever is on
# screen — a floating dialog from any app silently replaces canvas
# pixels. `-l<windowid>` captures only the herdr-ui window surface.
WIN_ID="$(swift "$REPO_ROOT/scripts/window/gpui-id.swift" "$APP_PID" | head -1)"
[[ "$WIN_ID" =~ ^[0-9]+$ ]] || fail "could not resolve herdr-ui window id"
shot() {
  local name="$1"
  # -o: no shadow; -l: capture the window itself (any position/size,
  # immune to overlapping windows from other apps).
  screencapture -o -x -l"$WIN_ID" "$OUT/$name.png" || fail "screencapture failed for $name"
  echo "captured $OUT/$name.png"
}
shot "01-fixture-initial"
sleep 2
shot "02-fixture-settled"

echo "done: $OUT (diagnostics: $DIAG_DIR)"
