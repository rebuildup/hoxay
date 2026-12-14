#!/usr/bin/env bash
# #1102 Phase 4 — autonomous CPUI right-panel lifecycle verification.
#
# Drives the REAL packaged (or CPUI_APP_BIN) hoxay-cpui window through
# OS-level input — CGEvent keyboard for the ⌘K palette and CGEvent
# mouse for the docked tab bar — against an isolated herdr session and
# isolated config/state, then correlates three independent evidence
# streams into a verdict:
#
#   1. persisted UI state  — <config>/hoxay-cpui-ui-state.json
#      `herdr-t3:right-panel:v1` scope record (isOpen / activeSurfaceId /
#      surfaces) — ground truth for open / switch / close acts.
#   2. surface state file  — HOXAY_CPUI_SURFACE_STATE_FILE jsonl,
#      terminal (non-loading) kind/reason per surface.
#   3. bridge stderr       — `[plugin-op] id=… stage=… queue_ms=…
#      exec_ms=… outcome=…` / `begin|end … total_ms=… result=…`
#      lifecycle lines (#1102) with request-id correlation.
#
# No product debug socket and no fixture UI: every act is real OS input
# on the real window. The user's live session and GUI are untouched —
# the app under test binds HERDR_SOCKET to the isolated fixture session
# and HERDR_T3_CONFIG_DIR/XDG_STATE_HOME to a mktemp profile, so the
# single-instance guard (keyed by socket) admits it alongside the
# daily-driver install.
#
# Usage: scripts/verify/cpui-panel.sh [evidence-dir]
#   env: UI_SESSION        isolated herdr session (default ht3cpui —
#                          the dedicated capture fixture, already seeded
#                          with workspaces and the plugin fleet)
#        CPUI_APP_BIN     app binary (default the managed install
#                          ~/Applications/hoxay.app/Contents/MacOS/hoxay;
#                          point at target/debug/hoxay-cpui for dev legs —
#                          note bundle-less binaries may fail to become
#                          frontmost, which the occlusion/frontmost probes
#                          report honestly)
#        CPUI_WINDOW_SIZE window size hint (default 1440x900)
#        UI_BUDGET_RUN / UI_LEASE_FILE  watchdog/lease (harness/ui)
#        CPUI_PANEL_PHASES comma list to run a subset
#          (open-sessions,refresh-sessions,switch-machines,close-panel)
set -euo pipefail
REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

OUT="${1:-$(mktemp -d -t cpui-panel-verify)}"
SESSION="${UI_SESSION:-ht3cpui}"
SOCK="${HERDR_SOCKET:-$HOME/.config/herdr/sessions/$SESSION/herdr.sock}"
APP_BIN="${CPUI_APP_BIN:-$HOME/Applications/hoxay.app/Contents/MacOS/hoxay}"
WIN_SIZE="${CPUI_WINDOW_SIZE:-1440x900}"
PHASES="${CPUI_PANEL_PHASES:-open-sessions,refresh-sessions,switch-machines,close-panel}"

mkdir -p "$OUT/shots"
DIAG_DIR="$OUT"

# --- isolation guard (same contract as capture22/cpui.sh) -------------
case "$SOCK" in
  *"/sessions/$SESSION/"*) ;;
  *) echo "cpui-panel: HERDR_SOCKET '$SOCK' is not the isolated session '$SESSION'" >&2; exit 1 ;;
esac
[[ "$(uname -s)" == "Darwin" ]] || { echo "cpui-panel: macOS leg only" >&2; exit 1; }
[[ -x "$APP_BIN" ]] || { echo "cpui-panel: app binary not executable: $APP_BIN" >&2; exit 1; }
command -v swiftc >/dev/null || { echo "cpui-panel: swiftc missing" >&2; exit 1; }
command -v screencapture >/dev/null || { echo "cpui-panel: screencapture missing" >&2; exit 1; }

ISO_STATE="$(mktemp -d -t cpui-panel-state)"
CONFIG_DIR="$ISO_STATE/herdr-t3-config"
mkdir -p "$CONFIG_DIR"
APP_LOG="$DIAG_DIR/hoxay-cpui.log"
SURFACE_STATE="$DIAG_DIR/cpui-surface-state.jsonl"
UI_STATE="$CONFIG_DIR/hoxay-cpui-ui-state.json"
ENV_FILE="$DIAG_DIR/app.env"
OPS_DIR="$DIAG_DIR/ops"
mkdir -p "$OPS_DIR"
PIDS_FILE="$DIAG_DIR/pids.txt"
: >"$PIDS_FILE"
WATCHDOG_LOG="$DIAG_DIR/watchdog.log"
WATCHDOG_PID=""
APP_PID=""

record_pid() { echo "$1 $2" >>"$PIDS_FILE"; }

cleanup() {
  [[ -n "$APP_PID" ]] && kill "$APP_PID" 2>/dev/null || true
  if [[ -s "$PIDS_FILE" ]]; then
    bun harness/ui/reap-cli.ts --pids-file "$PIDS_FILE" >/dev/null 2>&1 || true
  fi
  [[ -n "$WATCHDOG_PID" ]] && kill "$WATCHDOG_PID" 2>/dev/null || true
  rm -rf "$ISO_STATE"
}
trap cleanup EXIT
fail() { echo "cpui-panel: $*" >&2; echo "diagnostics kept at: $DIAG_DIR" >&2; exit 1; }

# --- watchdog/lease (same discipline as capture22/cpui.sh) -------------
LEASE_ARGS=()
if [[ "${CPUI_SKIP_LEASE:-0}" == "1" ]]; then
  LEASE_ARGS=(--no-lease)
elif [[ -n "${UI_LEASE_FILE:-}" ]]; then
  LEASE_ARGS=(--lease-file "$UI_LEASE_FILE")
fi
bun harness/ui/watchdog-cli.ts \
  --budget-ms "${UI_BUDGET_RUN:-300000}" \
  --pids-file "$PIDS_FILE" \
  --diag-dir "$DIAG_DIR" \
  --label "cpui-panel $SESSION" \
  ${LEASE_ARGS[@]+"${LEASE_ARGS[@]}"} \
  --owner "${USER:-?}@$(hostname)" \
  --worktree "$REPO_ROOT" \
  --session "$SESSION" \
  >"$WATCHDOG_LOG" 2>&1 &
WATCHDOG_PID=$!
sleep 0.5
kill -0 "$WATCHDOG_PID" 2>/dev/null || { cat "$WATCHDOG_LOG" >&2; fail "watchdog/lease failed to start"; }

# --- isolated herdr session --------------------------------------------
if [[ ! -S "$SOCK" ]]; then
  herdr --session "$SESSION" server >"$DIAG_DIR/herdr.log" 2>&1 &
  HERDR_PID=$!
  record_pid "$HERDR_PID" herdr-server
fi
for i in $(seq 1 60); do [[ -S "$SOCK" ]] && break; sleep 0.5; done
[[ -S "$SOCK" ]] || fail "herdr session socket did not appear: $SOCK"

# --- launch the real window with the isolated profile ------------------
{
  printf 'HERDR_SOCKET=%s\n' "$SOCK"
  printf 'HERDR_T3_CONFIG_DIR=%s\n' "$CONFIG_DIR"
  printf 'XDG_STATE_HOME=%s\n' "$ISO_STATE"
  printf 'HOXAY_CPUI_WINDOW_SIZE=%s\n' "$WIN_SIZE"
  printf 'HOXAY_CPUI_READY_FILE=%s\n' "$DIAG_DIR/cpui-terminal-painted"
  printf 'HOXAY_CPUI_SURFACE_READY_FILE=%s\n' "$DIAG_DIR/cpui-surface-settled"
  printf 'HOXAY_CPUI_SURFACE_STATE_FILE=%s\n' "$SURFACE_STATE"
} >"$ENV_FILE"

( set -a; . "$ENV_FILE"; set +a; exec "$APP_BIN" ) >"$APP_LOG" 2>&1 &
APP_PID=$!
record_pid "$APP_PID" hoxay-cpui
APP_HOST_PID="$(pgrep -n -x "$(basename "$APP_BIN")" 2>/dev/null || true)"
[[ "$APP_HOST_PID" =~ ^[0-9]+$ ]] || APP_HOST_PID="$APP_PID"
echo "APP_PID=$APP_PID APP_HOST_PID=$APP_HOST_PID BIN=$APP_BIN" >"$DIAG_DIR/app-pids.txt"

# Wait for bridge_ready + a real window (deadline 45 s — packaged cold
# start on a busy machine has been observed near 20 s).
ok=0
for i in $(seq 1 180); do
  grep -q '"stage":"startup.bridge_ready"' "$APP_LOG" 2>/dev/null && { ok=1; break; }
  kill -0 "$APP_PID" 2>/dev/null || fail "app exited during startup; see $APP_LOG"
  sleep 0.25
done
[[ $ok == 1 ]] || fail "bridge_ready mark not seen within 45s; see $APP_LOG"
echo "startup: bridge_ready at ~$((i*250))ms poll"

# Artifact identity for the evidence record.
APP_SHA="$(shasum -a 256 "$APP_BIN" | awk '{print $1}')"
{
  echo "{"
  echo "  \"app_bin\": \"$APP_BIN\","
  echo "  \"app_sha256\": \"$APP_SHA\","
  echo "  \"session\": \"$SESSION\","
  echo "  \"socket\": \"$SOCK\","
  echo "  \"pid\": $APP_PID,"
  echo "  \"host_pid\": $APP_HOST_PID,"
  echo "  \"window_size\": \"$WIN_SIZE\""
  echo "}"
} >"$DIAG_DIR/target.json"

# --- input driver --------------------------------------------------------
swiftc -O -o "$DIAG_DIR/cpui-panel-macos" scripts/verify/cpui-panel-macos.swift \
  || fail "swiftc build of cpui-panel-macos.swift failed"
chmod +x "$DIAG_DIR/cpui-panel-macos"

DRIVER=("$DIAG_DIR/cpui-panel-macos" --pid "$APP_HOST_PID" --shot-dir "$DIAG_DIR/shots")

run_ops() { # name, then ops on stdin
  local name="$1"; shift
  local f="$OPS_DIR/$name.ops"
  cat >"$f"
  "${DRIVER[@]}" --ops-file "$f" --report "$DIAG_DIR/ops-$name.json" \
    >"$DIAG_DIR/ops-$name.log" 2>&1 \
    || { cat "$DIAG_DIR/ops-$name.log" >&2; fail "driver failed on ops $name"; }
  cat "$DIAG_DIR/ops-$name.log" | grep '^op\[' || true
}

# Poll the persisted panel scope until `want` holds or deadline passes.
# want: open:<surface-id-substr> | closed | any
panel_state() { # prints one json object per persisted scope
  python3 - "$UI_STATE" <<'PY' 2>/dev/null || true
import json, sys
p = sys.argv[1]
try:
    doc = json.load(open(p))
except Exception:
    sys.exit(0)
v = doc.get("herdr-t3:right-panel:v1")
if isinstance(v, dict):
    for scope, st in v.items():
        if isinstance(st, dict):
            print(json.dumps({"scope": scope, **st}))
PY
}

wait_panel() { # want open:<surface-id>|closed|any, timeout_ms
  # panel_state emits compact json.dumps — keys have no space after ':'.
  local want="$1" tmo="${2:-8000}" i=0 st=""
  while [ $i -lt $((tmo / 200)) ]; do
    st="$(panel_state)"
    case "$want" in
      any)    [ -n "$st" ] && { echo "$st"; return 0; } ;;
      closed) [ -n "$st" ] && ! echo "$st" | grep -q '"isOpen":true' && { echo "$st"; return 0; } ;;
      open:*) local sub="${want#open:}"
              echo "$st" | grep '"isOpen":true' | grep -q "\"activeSurfaceId\":\"$sub\"" && { echo "$st"; return 0; } ;;
    esac
    sleep 0.2; i=$((i+1))
  done
  echo "$st"; return 1
}

# Poll the surface-state file for a terminal kind on <surface>.
wait_surface_state() { # surface, timeout_ms → prints last matching line
  local surf="$1" tmo="${2:-15000}" i=0
  while [ $i -lt $((tmo / 250)) ]; do
    if [ -f "$SURFACE_STATE" ] && grep -q "\"surface\":\"$surf\"" "$SURFACE_STATE" 2>/dev/null; then
      grep "\"surface\":\"$surf\"" "$SURFACE_STATE" | tail -1
      return 0
    fi
    sleep 0.25; i=$((i+1))
  done
  return 1
}

# Surface ids as persisted (`RightPanelSurface::id`): sessions →
# "sessions", machines → "machines" (kind-derived ids for the wired
# surfaces).
OPEN_SURFACE="sessions"; SWITCH_SURFACE="machines"
REFRESH_SEL="${CPUI_REFRESH_SEL:-}"

PHASE_LIST="$(echo "$PHASES" | tr ',' ' ')"
has_phase() { case " $PHASE_LIST " in *" $1 "*) return 0;; *) return 1;; esac; }

# --- phase: open-sessions -------------------------------------------------
if has_phase open-sessions; then
  echo "== phase open-sessions =="
  run_ops open-sessions <<'EOF'
mark before-open
palette Panel: Sessions
sleep 500
shot panel-open-requested
EOF
  ST="$(wait_panel "open:$OPEN_SURFACE" 8000 || true)"
  echo "panel state after open: $ST"
  SS="$(wait_surface_state sessions 20000 || true)"
  echo "surface state sessions: ${SS:-<none>}"
  echo "$ST" >"$DIAG_DIR/verdict-open-sessions.txt"
  echo "${SS:-}" >"$DIAG_DIR/verdict-surface-sessions.txt"
fi

# --- phase: refresh-sessions ----------------------------------------------
if has_phase refresh-sessions; then
  echo "== phase refresh-sessions =="
  # The surface Refresh button is a real click target; its position is
  # layout-derived (surface header row, right-aligned ghost button).
  # CPUI_REFRESH_CLICK="fx fy" window-relative fractions calibrate it;
  # unset → the phase degrades to a palette re-activation + pump-cycle
  # note rather than a fake pass.
  if [ -n "${CPUI_REFRESH_CLICK:-}" ]; then
    set -- $CPUI_REFRESH_CLICK
    run_ops refresh-sessions <<EOF
mark before-refresh
click-at $1 $2
sleep 500
shot panel-refreshed
EOF
  else
    run_ops refresh-sessions <<'EOF'
mark before-refresh
palette Panel: Sessions
sleep 500
shot panel-refresh-requested
EOF
    echo "note: CPUI_REFRESH_CLICK unset — refresh leg used palette re-activation, not the Refresh button"
  fi
  SS="$(wait_surface_state sessions 20000 || true)"
  echo "surface state sessions after refresh: ${SS:-<none>}"
  echo "${SS:-}" >"$DIAG_DIR/verdict-surface-sessions-refresh.txt"
fi

# --- phase: switch-machines ------------------------------------------------
if has_phase switch-machines; then
  echo "== phase switch-machines =="
  run_ops switch-machines <<'EOF'
mark before-switch
palette Panel: Machines
sleep 500
shot panel-switched
EOF
  ST="$(wait_panel "open:$SWITCH_SURFACE" 8000 || true)"
  echo "panel state after switch: $ST"
  SS="$(wait_surface_state machines 20000 || true)"
  echo "surface state machines: ${SS:-<none>}"
  echo "$ST" >"$DIAG_DIR/verdict-switch-machines.txt"
  echo "${SS:-}" >"$DIAG_DIR/verdict-surface-machines.txt"
fi

# --- phase: close-panel ----------------------------------------------------
if has_phase close-panel; then
  echo "== phase close-panel =="
  run_ops close-panel <<'EOF'
mark before-close
click-hide-panel
sleep 800
shot panel-closed
EOF
  ST="$(wait_panel closed 8000 || true)"
  echo "panel state after close: $ST"
  echo "$ST" >"$DIAG_DIR/verdict-close-panel.txt"
fi

# --- collect + verdict ------------------------------------------------------
{
  python3 - "$DIAG_DIR/target.json" "$SURFACE_STATE" "$APP_LOG" "$PHASES" <<'PY'
import json, sys, re
target = json.load(open(sys.argv[1]))
surf_path, app_log, phases = sys.argv[2], sys.argv[3], sys.argv[4]
states = []
try:
    for line in open(surf_path):
        line = line.strip()
        if line:
            states.append(json.loads(line))
except FileNotFoundError:
    pass
op_lines = []
try:
    for line in open(app_log, errors="replace"):
        if "[plugin-op]" in line:
            op_lines.append(line.strip())
except FileNotFoundError:
    pass
print(json.dumps({
    "target": target,
    "phases": phases.split(","),
    "surface_states": states,
    "plugin_op_lines": op_lines,
}, indent=2))
PY
} >"$DIAG_DIR/summary.json"

echo "== evidence =="
ls -la "$DIAG_DIR" | grep -v '^total\|^d'
echo "app log: $APP_LOG ($(wc -l <"$APP_LOG" | tr -d ' ') lines, $(grep -c '\[plugin-op\]' "$APP_LOG" 2>/dev/null || echo 0) plugin-op records)"
echo "surface states:"
cat "$SURFACE_STATE" 2>/dev/null || echo "  <none>"
echo "done — diagnostics at $DIAG_DIR"
