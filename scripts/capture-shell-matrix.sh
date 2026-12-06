#!/usr/bin/env bash
# Same-state Electron↔CPUI composition-proof matrix (issue #1015 §2.6,
# parent #908): for each scenario the SAME herdr fixture state is
# captured twice — once by the real `hoxay-cpui` window
# (scripts/capture-cpui.sh) and once by the canonical Electron-leg
# React app (scripts/capture-electron-state.ts over headless Chrome +
# vite + the dev bridge) — into docs/design/evidence/shell-matrix/.
#
#   isolated herdr session (fresh 2-workspace fixture per scenario)
#     -> scenario mutations (pane split/zoom, extra workspaces, …)
#     -> canonical UI-state spec -> CPUI ui-state.json + Electron
#        localStorage injection (same keys, per-leg encoding)
#     -> CPUI window capture + Electron viewport capture
#
# Machine registry parity: both legs read
# `<XDG_STATE_HOME>/herdr/client/endpoints.json`, so one shared isolated
# state dir keeps the machine list identical. The multi-machine
# scenario seeds a (deliberately unreachable) SSH endpoint there and
# restarts the bridge so the folder/error state is live on both legs.
#
# Usage: scripts/capture-shell-matrix.sh [scenario ...]
#   default: all scenarios below
#   env: UI_SESSION (default ht3cpui), OUT (default
#        docs/design/evidence/shell-matrix), UI_BUDGET_RUN,
#        UI_LEASE_FILE (watchdog/lease passthrough to capture-cpui.sh),
#        CPUI_APP_BIN (prebuilt hoxay-cpui binary — the CPUI leg skips
#        its cargo build; used when the main checkout has unrelated
#        in-flight Rust edits).
set -euo pipefail
REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

SESSION="${UI_SESSION:-ht3cpui}"
SOCK="$HOME/.config/herdr/sessions/$SESSION/herdr.sock"
OUT="${OUT:-docs/design/evidence/shell-matrix}"
ISO_STATE="$(mktemp -d -t shell-matrix-state)"
TMP="$(mktemp -d -t shell-matrix-spec)"
DIAG_DIR="$TMP/diag"
mkdir -p "$DIAG_DIR"

# --- ports -------------------------------------------------------------
free_port() {
  python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()'
}
port_holder() { lsof -nP -iTCP:"$1" -sTCP:LISTEN 2>/dev/null | tail -n +2 | head -3; }
BRIDGE_PORT="$(free_port)"
VITE_PORT="$(free_port)"
CDP_PORT="$(free_port)"
for spec in "bridge:$BRIDGE_PORT" "vite:$VITE_PORT" "cdp:$CDP_PORT"; do
  name="${spec%%:*}"; port="${spec##*:}"
  if holder="$(port_holder "$port")" && [[ -n "$holder" ]]; then
    echo "capture-shell-matrix: port $port ($name) already in use:" >&2
    echo "$holder" >&2
    exit 1
  fi
done
VITE_BASE="http://localhost:$VITE_PORT/"
ELECTRON_PROFILE="$ISO_STATE/cdp-profile"

# --- process bookkeeping ----------------------------------------------
PIDS_FILE="$DIAG_DIR/pids.txt"
: >"$PIDS_FILE"
BRIDGE_PID=""
VITE_PID=""
HERDR_PID=""
record_pid() { echo "$1 $2" >>"$PIDS_FILE"; }

cleanup() {
  local status=$?
  for pid in "$BRIDGE_PID" "$VITE_PID"; do
    [[ -n "$pid" ]] && kill "$pid" 2>/dev/null || true
  done
  if [[ -s "$PIDS_FILE" ]]; then
    bun harness/ui/reap-cli.ts --pids-file "$PIDS_FILE" >/dev/null 2>&1 || true
  fi
  # Leave the fixture session running (same convention as
  # capture-cpui.sh): it is the dedicated ht3cpui session.
  # On success everything under TMP goes; on failure the diag dir is
  # kept so the caller can inspect vite/bridge/herdr logs.
  if [[ $status -eq 0 ]]; then
    rm -rf "$ISO_STATE" "$TMP"
  else
    rm -rf "$ISO_STATE"
    echo "diag kept: $DIAG_DIR" >&2
  fi
}
trap cleanup EXIT
fail() {
  echo "capture-shell-matrix: $*" >&2
  echo "diagnostics kept at: $DIAG_DIR" >&2
  exit 1
}

# The matrix itself does NOT hold the machine-global UI verification
# lease: each capture-cpui.sh leg acquires it for its own windowed
# capture (legs run sequentially, so there is no self-contention), and
# the Electron leg drives headless Chrome which needs no lease.

# --- fixture session ---------------------------------------------------
if [[ ! -S "$SOCK" ]]; then
  herdr --session "$SESSION" server >"$DIAG_DIR/herdr.log" 2>&1 &
  HERDR_PID=$!
  record_pid "$HERDR_PID" herdr-server
fi
for i in $(seq 1 60); do
  [[ -S "$SOCK" ]] && break
  sleep 0.5
done
[[ -S "$SOCK" ]] || fail "herdr session socket did not appear: $SOCK"

# --- Electron leg stack (bridge + vite, once per run) ------------------
bridge_up() {
  PORT="$BRIDGE_PORT" HERDR_T3_PORT="$BRIDGE_PORT" HERDR_SOCKET="$SOCK" \
    HERDR_T3_ALLOWED_ORIGINS="http://localhost:$VITE_PORT,http://127.0.0.1:$VITE_PORT" \
    XDG_STATE_HOME="$ISO_STATE" \
    bun run server >"$DIAG_DIR/bridge.log" 2>&1 &
  BRIDGE_PID=$!
  record_pid "$BRIDGE_PID" bridge
  # Wait on the bridge's own health route — on restart the vite server
  # is already up and would mask a dead bridge.
  for i in $(seq 1 60); do
    curl -sf -m 5 "http://localhost:$BRIDGE_PORT/api/health" >/dev/null 2>&1 && return 0
    sleep 0.5
  done
  return 1
}
# vite only needs to be up once; the bridge is restarted for
# multi-machine so endpoints.json is read fresh.
HERDR_T3_PORT="$BRIDGE_PORT" bun --bun vite --port "$VITE_PORT" --strictPort \
  >"$DIAG_DIR/vite.log" 2>&1 &
VITE_PID=$!
record_pid "$VITE_PID" vite
bridge_up || fail "bridge/vite did not come up (logs in $DIAG_DIR)"
# Vite reports "ready" well before it actually serves: it binds
# [::1] only and its first request triggers dep optimization, which
# under build load can take tens of seconds. Poll on a wall-clock
# deadline rather than a fixed iteration count.
local_deadline=$((SECONDS + 150))
while (( SECONDS < local_deadline )); do
  # Vite binds [::1] only while `localhost` may resolve IPv4-first;
  # accept either family.
  { curl -sf -m 5 "http://localhost:$VITE_PORT/" >/dev/null 2>&1 \
    || curl -sf -m 5 "http://[::1]:$VITE_PORT/" >/dev/null 2>&1; } && break
  sleep 1
done
{ curl -sf -m 5 "http://localhost:$VITE_PORT/" >/dev/null 2>&1 \
  || curl -sf -m 5 "http://[::1]:$VITE_PORT/" >/dev/null 2>&1; } \
  || fail "vite did not come up"
echo "electron leg stack up: bridge=:$BRIDGE_PORT vite=:$VITE_PORT cdp=:$CDP_PORT"

# --- fixture helpers ----------------------------------------------------
# Same deterministic seed as capture-cpui.sh / ui-electron.sh: two
# workspaces ui-a/ui-b, each with a scrollback-rich pane. Globals carry
# the ids into the scenario mutators and UI-state specs.
WS_A_ID="" PANE_A="" PANE_B=""

seed_fixture() {
  for ws in $(herdr --session "$SESSION" workspace list | python3 -c "import json,sys; [print(w['workspace_id']) for w in json.load(sys.stdin)['result']['workspaces']]"); do
    herdr --session "$SESSION" workspace close "$ws" >/dev/null
  done
  local ws_a ws_b
  ws_a=$(herdr --session "$SESSION" workspace create --label ui-a --no-focus | python3 -c "import json,sys; d=json.load(sys.stdin)['result']; print(d['workspace']['workspace_id'], d['root_pane']['pane_id'])")
  ws_b=$(herdr --session "$SESSION" workspace create --label ui-b --no-focus | python3 -c "import json,sys; d=json.load(sys.stdin)['result']; print(d['workspace']['workspace_id'], d['root_pane']['pane_id'])")
  read -r WS_A_ID PANE_A <<<"$ws_a"
  local _id_b
  read -r _id_b PANE_B <<<"$ws_b"
  herdr --session "$SESSION" pane run "$PANE_A" "seq 1 400; cat" >/dev/null
  herdr --session "$SESSION" pane run "$PANE_B" "seq 101 500; cat" >/dev/null
  for p in "$PANE_A" "$PANE_B"; do
    local max=""
    for i in $(seq 1 40); do
      max=$(herdr --session "$SESSION" pane get "$p" | python3 -c "import json,sys; print(json.load(sys.stdin)['result']['pane']['scroll']['max_offset_from_bottom'])")
      [[ "$max" -gt 300 ]] && break
      sleep 0.5
    done
    [[ "$max" -gt 300 ]] || fail "fixture pane $p did not accumulate scrollback (max=$max)"
  done
  # Deterministic active workspace on both legs.
  herdr --session "$SESSION" workspace focus "$WS_A_ID" >/dev/null
  echo "seeded $SESSION: $WS_A_ID (ui-a) + $_id_b (ui-b)"
}

# --- canonical UI-state spec --------------------------------------------
# One semantic spec per scenario; two encodings are derived:
#   CPUI   -> $ISO_STATE/herdr-t3-config/hoxay-cpui-ui-state.json
#             (flat key -> JSON value, verbatim)
#   Electron -> {"set": {key: JSON.stringify(value)}, "remove": [...]}
#             consumed by capture-electron-state.ts
# Keys the app may have persisted on a previous leg run are removed on
# the Electron side; the CPUI file is rewritten wholesale each scenario.
KNOWN_UI_KEYS=(
  "herdr-t3:sidebar-open"
  "herdr-t3:sidebar-width"
  "herdr-t3:right-panel:v1"
  "herdr-t3:context-card:v1"
)

SPEC_SET="{}"
write_spec() { # $1 = scenario name; reads SPEC_SET (JSON object literal)
  SPEC_CPUI="$ISO_STATE/herdr-t3-config/hoxay-cpui-ui-state.json"
  SPEC_ELEC="$TMP/electron-state-$1.json"
  mkdir -p "$ISO_STATE/herdr-t3-config"
  python3 - "$SPEC_SET" "$SPEC_CPUI" "$SPEC_ELEC" "${KNOWN_UI_KEYS[@]}" <<'PY'
import json, sys
spec_set_raw, cpui_path, elec_path = sys.argv[1], sys.argv[2], sys.argv[3]
known = sys.argv[4:]
spec_set = json.loads(spec_set_raw)
assert isinstance(spec_set, dict)
json.dump(spec_set, open(cpui_path, "w"))
elec_set = {k: json.dumps(v, separators=(",", ":")) for k, v in spec_set.items()}
elec_remove = [k for k in known if k not in spec_set]
json.dump({"set": elec_set, "remove": elec_remove}, open(elec_path, "w"))
PY
}

# --- scenario definitions ------------------------------------------------
# Each scenario: optional MUTATE (herdr fixture ops after seed),
# optional SPEC_SET override, WIN size, ELEC viewport.
SC_WIN="1440x900"
SC_VIEWPORT="1440x900"
SC_SELECT_WS="ui-a"

mutate_single()   { :; }
mutate_sidebar_closed() { :; }
mutate_panel_open() { :; }
mutate_panel_keep() { :; }
mutate_split_right() {
  local out new_pane
  out=$(herdr --session "$SESSION" pane split "$PANE_A" --direction right --ratio 0.5)
  new_pane=$(python3 -c "import json,sys; d=json.load(sys.stdin); r=d.get('result',d); print((r.get('pane') or r.get('new_pane') or {}).get('pane_id',''))" <<<"$out")
  [[ -n "$new_pane" ]] || fail "pane split did not report a new pane id: $out"
  herdr --session "$SESSION" pane run "$new_pane" "seq 201 320; cat" >/dev/null
}
mutate_zoomed() {
  herdr --session "$SESSION" pane zoom "$PANE_A" --on >/dev/null
}
mutate_overflow() {
  local i
  for i in c d e f g h; do
    herdr --session "$SESSION" workspace create --label "ui-$i" --no-focus >/dev/null
  done
}
mutate_narrow() { :; }
mutate_multi_machine() { :; }
mutate_pane_menu() { :; }
mutate_panel_add() { :; }
mutate_context_card() { :; }

spec_single()     { SPEC_SET='{}'; }
spec_sidebar_closed() {
  SPEC_SET='{"herdr-t3:sidebar-open": false}'
}
spec_panel_open() {
  SPEC_SET=$(python3 - "$WS_A_ID" <<'PY'
import json, sys
ws = sys.argv[1]
scope = "local\n" + ws
by_scope = {scope: {
    "isOpen": True,
    "activeSurfaceId": "machines",
    "surfaces": [
        {"id": "machines", "kind": "machines"},
        {"id": "sessions", "kind": "sessions"},
    ],
}}
print(json.dumps({"herdr-t3:right-panel:v1": by_scope}))
PY
)
}
spec_panel_keep() {
  # Panel hidden but surfaces retained — the keep-mounted contract:
  # canvas returns to full width, tabs survive for reopen.
  SPEC_SET=$(python3 - "$WS_A_ID" <<'PY'
import json, sys
ws = sys.argv[1]
scope = "local\n" + ws
by_scope = {scope: {
    "isOpen": False,
    "activeSurfaceId": "machines",
    "surfaces": [
        {"id": "machines", "kind": "machines"},
        {"id": "sessions", "kind": "sessions"},
    ],
}}
print(json.dumps({"herdr-t3:right-panel:v1": by_scope}))
PY
)
}
spec_split_right()      { SPEC_SET='{}'; }
spec_zoomed()     { SPEC_SET='{}'; }
spec_overflow()   { SPEC_SET='{}'; }
spec_narrow()     { SPEC_SET='{}'; }
spec_multi_machine() { SPEC_SET='{}'; }
spec_pane_menu() {
  # Interaction leg (#1015 §2.6): the ⋯ pane-actions DropdownMenu open.
  # CPUI fires it via the capture-action hook; the Electron leg clicks
  # `[aria-label="Pane actions"]` (ELEC_ACTION).
  SPEC_SET='{"hoxay-cpui:capture-action": "pane-menu"}'
}
spec_panel_add() {
  # Interaction leg (#1015 §2.6): the right-panel "+" add-surface
  # MenuPopup open. Panel stays open on the seeded machines+sessions
  # surfaces; CPUI fires via the capture-action hook, the Electron
  # leg clicks `[aria-label="Add panel surface"]`.
  SPEC_SET=$(python3 - "$WS_A_ID" <<'PY'
import json, sys
ws = sys.argv[1]
scope = "local\n" + ws
by_scope = {scope: {
    "isOpen": True,
    "activeSurfaceId": "machines",
    "surfaces": [
        {"id": "machines", "kind": "machines"},
        {"id": "sessions", "kind": "sessions"},
    ],
}}
print(json.dumps({
    "herdr-t3:right-panel:v1": by_scope,
    "hoxay-cpui:capture-action": "panel-add",
}))
PY
)
}

spec_context_card() {
  # Interaction leg (#1015 §1.5): `WorkspaceContextCard` open over the
  # canvas. Both legs read the same persisted `herdr-t3:context-card:v1`
  # open flag keyed `local\n<workspace-id>`; no click action needed —
  # the card renders on load.
  SPEC_SET=$(python3 - "$WS_A_ID" <<'PY'
import json, sys
ws = sys.argv[1]
scope = "local\n" + ws
print(json.dumps({
    "herdr-t3:context-card:v1": {scope: True},
}))
PY
)
}

# Scenario function names use underscores (bash identifiers cannot
# contain the dashes used in scenario/shot names).
run_leg() { # $1 = scenario name (dashes ok), $2 = underscored fn suffix
  local sc="$1" fn="$2"
  echo "=== scenario: $sc ==="
  seed_fixture
  "mutate_$fn"
  "spec_$fn"
  write_spec "$sc"
  ELEC_UI_STATE_JSON="$TMP/electron-state-$sc.json" \
  ELEC_VIEWPORT="$SC_VIEWPORT" \
  ELEC_CDP_PORT="$CDP_PORT" \
  HERDR_T3_CDP_PROFILE="$ELECTRON_PROFILE" \
  ELEC_SELECT_WORKSPACE="$SC_SELECT_WS" \
  UI_SESSION="$SESSION" \
    env CPUI_KEEP_FIXTURE=1 CPUI_SCENARIO="$sc" CPUI_WINDOW_SIZE="$SC_WIN" \
      CPUI_XDG_STATE_HOME="$ISO_STATE" \
      ./scripts/capture-cpui.sh "$OUT/$sc/cpui" || fail "cpui leg failed: $sc"
  ELEC_UI_STATE_JSON="$TMP/electron-state-$sc.json" \
  ELEC_VIEWPORT="$SC_VIEWPORT" \
  ELEC_CDP_PORT="$CDP_PORT" \
  HERDR_T3_CDP_PROFILE="$ELECTRON_PROFILE" \
  ELEC_SELECT_WORKSPACE="$SC_SELECT_WS" \
  ELEC_ACTION="${SC_ACTION:-}" \
  UI_SESSION="$SESSION" \
  HERDR_SOCKET="$SOCK" \
  HERDR_VERIFY_SESSION="$SESSION" \
    bun scripts/capture-electron-state.ts "$OUT/$sc/electron.png" "$VITE_BASE" \
    || fail "electron leg failed: $sc"
}

# --- scenario table -------------------------------------------------------
# name|window|viewport|select-workspace
SCENARIOS_ALL=(
  "single"
  "sidebar-closed"
  "panel-open"
  "panel-keep"
  "split-right"
  "zoomed"
  "overflow"
  "narrow"
  "multi-machine"
  "pane-menu"
  "panel-add"
  "context-card"
)

if [[ $# -gt 0 ]]; then
  SCENARIOS=("$@")
else
  SCENARIOS=("${SCENARIOS_ALL[@]}")
fi

for sc in "${SCENARIOS[@]}"; do
  # Per-scenario viewport/state/action knobs.
  SC_WIN="1440x900"; SC_VIEWPORT="1440x900"; SC_SELECT_WS="ui-a"; SC_ACTION=""
  case "$sc" in
    narrow) SC_WIN="900x640"; SC_VIEWPORT="900x640" ;;
    pane-menu) SC_ACTION="pane-menu" ;;
    panel-add) SC_ACTION="panel-add" ;;
  esac
  # multi-machine runs last in the default order; it needs the bridge
  # restarted after endpoints.json appears.
  if [[ "$sc" == "multi-machine" && -z "${MATRIX_MULTI_DONE:-}" ]]; then
    mkdir -p "$ISO_STATE/herdr/client"
    cat >"$ISO_STATE/herdr/client/endpoints.json" <<'JSON'
{"ssh":[{"id":"m-matrix-fixture","label":"matrix-fixture","target":"matrix-fixture.invalid:22","session":"default","enabled":true}]}
JSON
    kill "$BRIDGE_PID" 2>/dev/null || true
    sleep 1
    bridge_up || fail "bridge restart for multi-machine failed"
    MATRIX_MULTI_DONE=1
  fi
  fn="${sc//-/_}"
  if declare -f "mutate_$fn" >/dev/null && declare -f "spec_$fn" >/dev/null; then
    run_leg "$sc" "$fn"
  else
    fail "unknown scenario: $sc"
  fi
done

echo "done: $OUT"
