#!/usr/bin/env bash
# Same-state Electron↔CPUI composition-proof matrix (issue #1015 §2.6,
# parent #908): for each scenario the SAME herdr fixture state is
# captured twice — once by the real `hoxay-cpui` window
# (scripts/capture/cpui.sh) and once by the canonical Electron-leg
# React app (scripts/electron/capture-state.ts over headless Chrome +
# vite + the dev bridge) — into docs/design/evidence/shell-matrix/.
#
# Authority note (ADR-0043, #1309): this matrix is same-state
# *regression* evidence, not visual acceptance. CPUI visual
# acceptance compares the CPUI capture against the applicable Pen
# frame export (docs/design/cpui/pen-canonical.md §10,
# scripts/pen/export.sh); Electron↔CPUI pixel deltas that merely
# reflect the superseded Electron appearance are not FAILs.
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
# Usage: scripts/matrix/capture-shell.sh [scenario ...]
#   default: all scenarios below
#   env: UI_SESSION (default: a run-unique ht3cpui-matrix-* session),
#        OUT (default docs/design/evidence/shell-matrix),
#        UI_BUDGET_RUN (per-leg CPUI watchdog budget, passthrough),
#        MATRIX_BUDGET_MS (whole-run watchdog/lease budget, default 1h),
#        MATRIX_READY_MS (per-service readiness deadline, default 30s),
#        UI_LEASE_FILE (watchdog/lease passthrough to capture-cpui.sh),
#        CPUI_APP_BIN (prebuilt hoxay-cpui binary — the CPUI leg skips
#        its cargo build; used when the main checkout has unrelated
#        in-flight Rust edits).
set -euo pipefail
REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

RUN_ID="$(date +%Y%m%d-%H%M%S)-$$"
SESSION="${UI_SESSION:-ht3cpui-matrix-$RUN_ID}"
SOCK="$HOME/.config/herdr/sessions/$SESSION/herdr.sock"
OUT="${OUT:-docs/design/evidence/shell-matrix}"
ISO_STATE="$(mktemp -d -t shell-matrix-state)"
TMP="$(mktemp -d -t shell-matrix-spec)"
# Diagnostics must survive a failed run: keep them under the repo's .tmp
# (transient, untracked) instead of inside the mktemp spec dir that cleanup
# removes on success.
DIAG_DIR="$REPO_ROOT/.tmp/shell-matrix-diag/$RUN_ID"
mkdir -p "$DIAG_DIR"
START_MS="$(python3 -c 'import time; print(int(time.time()*1000))')"
STAGE="init"
LAST_PROBE=""
FAILED=0
MATRIX_READY_MS="${MATRIX_READY_MS:-30000}"
MATRIX_BUDGET_MS="${MATRIX_BUDGET_MS:-3600000}"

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
VITE_BASE="http://127.0.0.1:$VITE_PORT/"
ELECTRON_PROFILE="$ISO_STATE/cdp-profile"

# --- process bookkeeping ----------------------------------------------
PIDS_FILE="$DIAG_DIR/pids.txt"
: >"$PIDS_FILE"
WATCHDOG_LOG="$DIAG_DIR/watchdog.log"
BRIDGE_PID=""
VITE_PID=""
HERDR_PID=""
WATCHDOG_PID=""
record_pid() { echo "$1 $2" >>"$PIDS_FILE"; }

now_ms() { python3 -c 'import time; print(int(time.time()*1000))'; }

write_run_json() {
  python3 - "$DIAG_DIR/run.json" <<'PY'
import json, os, subprocess, sys
path = sys.argv[1]
def git(*args):
    try:
        return subprocess.check_output(["git", *args], text=True).strip()
    except Exception:
        return ""
scenarios = os.environ.get("MATRIX_SCENARIOS", "").split()
doc = {
    "runId": os.environ.get("RUN_ID", ""),
    "startedAt": os.environ.get("STARTED_AT", ""),
    "repoRoot": os.environ.get("REPO_ROOT", ""),
    "gitSha": git("rev-parse", "HEAD"),
    "gitBranch": git("rev-parse", "--abbrev-ref", "HEAD"),
    "session": os.environ.get("SESSION", ""),
    "socket": os.environ.get("SOCK", ""),
    "out": os.environ.get("OUT", ""),
    "ports": {
        "bridge": int(os.environ.get("BRIDGE_PORT", "0") or 0),
        "vite": int(os.environ.get("VITE_PORT", "0") or 0),
        "cdp": int(os.environ.get("CDP_PORT", "0") or 0),
    },
    "scenarios": scenarios,
}
json.dump(doc, open(path, "w"), indent=2)
PY
}

write_failure_json() {
  FAIL_MESSAGE="$*" \
  FAIL_STAGE="$STAGE" \
  FAIL_ELAPSED_MS="$(( $(now_ms) - START_MS ))" \
  FAIL_LAST_PROBE="$LAST_PROBE" \
  FAIL_PIDS_FILE="$PIDS_FILE" \
  python3 - "$DIAG_DIR/failure.json" <<'PY'
import json, os, subprocess, sys
path = sys.argv[1]
run_path = os.path.join(os.path.dirname(path), "run.json")
doc = {}
try:
    doc = json.load(open(run_path))
except Exception:
    pass
pids = []
pids_file = os.environ.get("FAIL_PIDS_FILE", "")
if pids_file and os.path.exists(pids_file):
    for line in open(pids_file):
        line = line.strip()
        if not line:
            continue
        pid_s, _, label = line.partition(" ")
        try:
            pid = int(pid_s)
        except ValueError:
            continue
        try:
            out = subprocess.check_output(
                ["ps", "-p", str(pid), "-o", "pid=,stat=,command="],
                text=True,
                stderr=subprocess.DEVNULL,
            ).strip()
        except Exception:
            out = ""
        alive = bool(out)
        stat = ""
        command = ""
        if out:
            parts = out.split(None, 2)
            if len(parts) >= 2:
                stat = parts[1]
            if len(parts) >= 3:
                command = parts[2]
        pids.append({"pid": pid, "label": label.strip(), "alive": alive, "stat": stat, "command": command})
doc.update({
    "failedAt": __import__("datetime").datetime.now(__import__("datetime").timezone.utc).isoformat(),
    "stage": os.environ.get("FAIL_STAGE", ""),
    "message": os.environ.get("FAIL_MESSAGE", ""),
    "elapsedMs": int(os.environ.get("FAIL_ELAPSED_MS", "0") or 0),
    "lastProbe": os.environ.get("FAIL_LAST_PROBE", ""),
    "processes": pids,
})
json.dump(doc, open(path, "w"), indent=2)
PY
}

cleanup() {
  local rc=0
  for pid in "$BRIDGE_PID" "$VITE_PID"; do
    if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || printf 'warn: could not stop pid %s\n' "$pid" >&2; fi
  done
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
  # Success removes the mktemp state/spec dirs; failure keeps DIAG_DIR (and
  # the spec dir for postmortem) under stable paths.
  if [[ "$FAILED" != "1" ]]; then
    rm -rf "$ISO_STATE" "$TMP" "$DIAG_DIR"
  else
    rm -rf "$ISO_STATE" "$TMP"
  fi
  return "$rc"
}
trap 'rc=$?; if ! cleanup && [[ $rc -eq 0 ]]; then rc=1; fi; exit $rc' EXIT
fail() {
  FAILED=1
  write_failure_json "$@" || printf 'warn: could not write failure json\n' >&2
  echo "capture-shell-matrix: $*" >&2
  echo "diagnostics kept at: $DIAG_DIR" >&2
  exit 1
}

# The matrix holds the machine-global UI verification lease for the whole
# run (fixture seed/mutate + bridge restart are shared state), while each
# capture-cpui.sh leg runs with CPUI_SKIP_LEASE=1 so it does not
# self-contend on the lease it would otherwise acquire per window.
LEASE_ARGS=()
[[ -n "${UI_LEASE_FILE:-}" ]] && LEASE_ARGS=(--lease-file "$UI_LEASE_FILE")
bun quality/harness/ui/watchdog-cli.ts \
  --budget-ms "$MATRIX_BUDGET_MS" \
  --pids-file "$PIDS_FILE" \
  --diag-dir "$DIAG_DIR" \
  --label "capture-shell-matrix $SESSION" \
  ${LEASE_ARGS[@]+"${LEASE_ARGS[@]}"} \
  --owner "${USER:-?}@$(hostname)" \
  --worktree "$REPO_ROOT" \
  --session "$SESSION" \
  --ports "bridge=$BRIDGE_PORT,vite=$VITE_PORT,cdp=$CDP_PORT" \
  >"$WATCHDOG_LOG" 2>&1 &
WATCHDOG_PID=$!
sleep 0.5
if ! kill -0 "$WATCHDOG_PID" 2>/dev/null; then
  cat "$WATCHDOG_LOG" >&2
  fail "watchdog/lease failed to start (see above)"
fi

# Bounded HTTP readiness: monotonic deadline, per-probe timeout capped by
# the remaining budget, no re-probe after success. The helper prints one
# JSON result; LAST_PROBE feeds failure.json.
wait_http() { # $1 = url, $2 = label
  STAGE="wait-$2"
  LAST_PROBE="$(bun scripts/readiness/capture-matrix.ts wait-http "$1" \
    --budget-ms "$MATRIX_READY_MS" --probe-timeout-ms 2000 --poll-ms 250)" || {
    return 1
  }
}
check_port() { # $1 = port, $2 = root pid, $3 = label
  STAGE="check-$3"
  LAST_PROBE="$(bun scripts/readiness/capture-matrix.ts check-port "$1" --root-pid "$2")" || {
    return 1
  }
}
kill_tree() { # $1 = pid, $2 = label — reap only this pid + descendants
  local f="$DIAG_DIR/reap-$2-$$.txt"
  echo "$1 $2" >"$f"
  if ! bun quality/harness/ui/reap-cli.ts --pids-file "$f" >/dev/null 2>&1; then
    printf 'error: process reap failed for %s\n' "$f" >&2
    rm -f "$f"
    return 1
  fi
  if kill -0 "$1" 2>/dev/null; then
    printf 'error: residue pid %s still running after reap (%s)\n' "$1" "$f" >&2
    rm -f "$f"
    return 1
  fi
  rm -f "$f"
}

export RUN_ID START_MS REPO_ROOT SESSION SOCK OUT BRIDGE_PORT VITE_PORT CDP_PORT \
  STARTED_AT="$(date -u +%Y-%m-%dT%H:%M:%SZ)"

# --- fixture session ---------------------------------------------------
if [[ ! -S "$SOCK" ]]; then
  herdr --session "$SESSION" server >"$DIAG_DIR/herdr.log" 2>&1 &
  HERDR_PID=$!
  record_pid "$HERDR_PID" herdr-server
fi
for _ in $(seq 1 60); do
  [[ -S "$SOCK" ]] && break
  sleep 0.5
done
[[ -S "$SOCK" ]] || fail "herdr session socket did not appear: $SOCK"

# --- Electron leg stack (bridge + vite, once per run) ------------------
# All URLs use 127.0.0.1 and vite is pinned to that bind: `localhost` can
# resolve to ::1 while the bridge binds IPv4, which produced the
# connect-timeout readiness failure this ticket fixes.
bridge_up() {
  STAGE="bridge-spawn"
  PORT="$BRIDGE_PORT" HERDR_T3_PORT="$BRIDGE_PORT" HERDR_SOCKET="$SOCK" \
    HERDR_T3_ALLOWED_ORIGINS="http://127.0.0.1:$VITE_PORT" \
    XDG_STATE_HOME="$ISO_STATE" \
    bun run server >"$DIAG_DIR/bridge.log" 2>&1 &
  BRIDGE_PID=$!
  record_pid "$BRIDGE_PID" bridge
  wait_http "http://127.0.0.1:$BRIDGE_PORT/api/health" bridge || return 1
  check_port "$BRIDGE_PORT" "$BRIDGE_PID" bridge || return 1
}
vite_up() {
  STAGE="vite-spawn"
  (cd "$REPO_ROOT/web" && HERDR_T3_PORT="$BRIDGE_PORT" bun --bun vite --host 127.0.0.1 --port "$VITE_PORT" --strictPort \
    >"$DIAG_DIR/vite.log" 2>&1) &
  VITE_PID=$!
  record_pid "$VITE_PID" vite
  wait_http "http://127.0.0.1:$VITE_PORT/" vite || return 1
  check_port "$VITE_PORT" "$VITE_PID" vite || return 1
}
STAGE="electron-stack"
vite_up || fail "vite did not come up (lastProbe in failure.json; logs in $DIAG_DIR)"
bridge_up || fail "bridge did not come up (lastProbe in failure.json; logs in $DIAG_DIR)"
echo "electron leg stack up: bridge=:$BRIDGE_PORT vite=:$VITE_PORT cdp=:$CDP_PORT"

# Warm the plugin checkouts the panel surfaces exercise (best-effort):
# the first `plugin_call` against a github-installed plugin can race
# the lazy checkout materialization, so whichever leg calls first eats
# a `plugin_exec_failed` while the other succeeds — a fabricated
# same-state diff. A genuinely broken install fails warmup softly; both
# legs then observe the same failure state, still a valid comparison.
STAGE="plugin-warmup"
bun scripts/warm_plugin_calls.ts "$BRIDGE_PORT" || printf 'warn: plugin warmup failed\n' >&2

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
    for _ in $(seq 1 40); do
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
mutate_sidebar_overflow() {
  # ~30 workspaces: ~32px rows against the ~900px viewport overflows
  # the workspace list while header/footer stay fixed (C3 proof).
  local i
  for i in $(seq -w 3 32); do
    herdr --session "$SESSION" workspace create --label "ui-ovf-$i" --no-focus >/dev/null
  done
}
mutate_tab_overflow() {
  # ~16 tabs overflow the 1440px tab strip and surface the scroll
  # chevrons the C3 contract names.
  local i
  for i in $(seq -w 2 16); do
    herdr --session "$SESSION" tab create --workspace "$WS_A_ID" --label "tab-$i" >/dev/null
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
spec_sidebar_overflow() { SPEC_SET='{}'; }
spec_tab_overflow()     { SPEC_SET='{}'; }
# `narrow` (900px ≤ RIGHT_PANEL_NARROW_QUERY) seeds the same open
# panel as `panel-open` — the capture proves the canonical `Sheet`
# overlay branch, not the docked column.
spec_narrow()     { spec_panel_open; }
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
  # Plugin-surface fixture (#1015 normal-card evidence): surface-gated
  # scenarios need saved machines for the `Saved machines` card — the
  # plugin's `list` merges live `herdr machine list --json`, which reads
  # <XDG_STATE_HOME>/herdr/client/endpoints.json. Seed valid entries for
  # the leg window and restore afterwards: a persistent seed would flip
  # every later scenario's sidebar into machine-folder grouping.
  # Format contract (herdr machine registry): {version:1, ssh:[{id =
  # 32 lowercase hex, label, target, session, enabled}]} — the
  # multi-machine scenario below writes the same shape.
  local endpoints_file="$ISO_STATE/herdr/client/endpoints.json"
  local endpoints_backup="" endpoints_had=0
  if [[ "${WAIT_SURFACE:-}" == "1" ]]; then
    mkdir -p "$ISO_STATE/herdr/client"
    if [[ -f "$endpoints_file" ]]; then
      endpoints_backup="$(cat "$endpoints_file")"
      endpoints_had=1
    fi
    cat >"$endpoints_file" <<'JSON'
{"version":1,"ssh":[{"id":"aa000000000000000000000000000001","label":"fixture-alpha","target":"fixture-alpha.invalid:22","session":"default","enabled":true},{"id":"aa000000000000000000000000000002","label":"fixture-beta","target":"fixture-beta.invalid:22","session":"default","enabled":true}]}
JSON
  fi
  restore_endpoints() {
    [[ "${WAIT_SURFACE:-}" == "1" ]] || return 0
    if [[ "$endpoints_had" == "1" ]]; then
      printf '%s' "$endpoints_backup" >"$endpoints_file"
    else
      rm -f "$endpoints_file"
    fi
  }
  ELEC_UI_STATE_JSON="$TMP/electron-state-$sc.json" \
  ELEC_VIEWPORT="$SC_VIEWPORT" \
  ELEC_CDP_PORT="$CDP_PORT" \
  HERDR_T3_CDP_PROFILE="$ELECTRON_PROFILE" \
  ELEC_SELECT_WORKSPACE="$SC_SELECT_WS" \
  UI_SESSION="$SESSION" \
    env CPUI_KEEP_FIXTURE=1 CPUI_SCENARIO="$sc" CPUI_WINDOW_SIZE="$SC_WIN" \
      CPUI_XDG_STATE_HOME="$ISO_STATE" CPUI_SKIP_LEASE=1 \
      CPUI_WAIT_SURFACE="$WAIT_SURFACE" \
      STAGE="scenario-$sc-cpui" \
      scripts/capture/cpui.sh "$OUT/$sc/cpui" || fail "cpui leg failed: $sc"
  STAGE="scenario-$sc-electron"
  ELEC_UI_STATE_JSON="$TMP/electron-state-$sc.json" \
  ELEC_STATE_JSON="$OUT/$sc/electron-state.json" \
  ELEC_VIEWPORT="$SC_VIEWPORT" \
  ELEC_CDP_PORT="$CDP_PORT" \
  HERDR_T3_CDP_PROFILE="$ELECTRON_PROFILE" \
  ELEC_SELECT_WORKSPACE="$SC_SELECT_WS" \
  ELEC_ACTION="${SC_ACTION:-}" \
  ELEC_EXPECT_PANEL="$EXPECT_PANEL" \
  ELEC_EXPECT_SURFACE="$EXPECT_SURFACE" \
  UI_SESSION="$SESSION" \
  HERDR_SOCKET="$SOCK" \
  HERDR_VERIFY_SESSION="$SESSION" \
    bun scripts/electron/capture-state.ts "$OUT/$sc/electron.png" "$VITE_BASE" \
    || fail "electron leg failed: $sc"
  # Fail-closed pair classification (#1015 2026-12-09 review): fold
  # both legs' surface-state records into <scenario>/pair.json via the
  # testable classifier (scripts/matrix/pair-verdict.ts). A pair whose
  # legs reached different terminal classes — wrong/absent surface,
  # loading, unobserved, settle timeout, status or reason mismatch —
  # is INVALID and excluded from the acceptance tally by
  # compare-shell.py. Same-state error pairs are valid *error-state*
  # evidence, not normal-case proof.
  GIT_SHA="$(git rev-parse HEAD 2>/dev/null)" || GIT_SHA="" \
  PAIR_SPEC_SET="${SPEC_SET:-{}}" PAIR_WAIT_SURFACE="${WAIT_SURFACE:-}" \
  PAIR_EXPECT_SURFACE="${EXPECT_SURFACE:-}" \
    bun scripts/matrix/pair-verdict.ts "$OUT/$sc" "$sc" "$SESSION" \
      "$WS_A_ID" "$PANE_A" "$PANE_B" || printf 'warn: pair verdict failed for %s\n' "$sc" >&2
  # Canvas sanity: the CPUI ready-file gate observes paint ops, not the
  # presented surface — a window-server compositing flake can yield a
  # fully black canvas while ops ran normally (observed 2026-12-08,
  # 2 of 4 `single` runs). Warn when the settled CPUI canvas is
  # degenerate vs the same-run Electron leg; healthy pairs sit near
  # 50% lit-pixel ratio, the flake near 2%.
  python3 - "$OUT/$sc" <<'PY' || printf 'warn: per-state analysis failed for %s\n' "$sc" >&2
import glob, sys
from PIL import Image
import numpy as np

sc_dir = sys.argv[1]
settled = sorted(glob.glob(f"{sc_dir}/cpui/*-settled.png"))
electron = f"{sc_dir}/electron.png"
if not settled or not __import__("os").path.exists(electron):
    sys.exit(0)

def lit(path):
    a = np.asarray(Image.open(path).convert("L"), dtype=np.float32)
    h, w = a.shape
    c = a[int(h * 0.075) :, int(w * 0.17) : int(w * 0.78)]
    return int((c > 100).sum())

e, c = lit(electron), lit(settled[-1])
if e > 500 and c * 5 < e:
    print(
        f"capture-shell-matrix: warning — {sc_dir} canvas looks "
        f"unpainted (cpui_lit={c} vs electron_lit={e}); suspect "
        "window-server capture flake, re-run the scenario",
        file=sys.stderr,
    )
PY
  restore_endpoints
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
  "sidebar-overflow"
  "tab-overflow"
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
export MATRIX_SCENARIOS="${SCENARIOS[*]}"
write_run_json

for sc in "${SCENARIOS[@]}"; do
  # Per-scenario viewport/state/action knobs.
  SC_WIN="1440x900"; SC_VIEWPORT="1440x900"; SC_SELECT_WS="ui-a"; SC_ACTION=""
  WAIT_SURFACE=""; EXPECT_PANEL=""; EXPECT_SURFACE=""
  case "$sc" in
    narrow) SC_WIN="900x640"; SC_VIEWPORT="900x640" ;;
    pane-menu) SC_ACTION="pane-menu" ;;
    panel-add) SC_ACTION="panel-add" ;;
  esac
  # Scenarios whose right panel is open on a plugin surface wait for
  # the surface to leave `loading` on both legs — panel-keep keeps the
  # panel closed, so it is excluded. The expected surface is declared
  # per scenario so both legs' settle gates and the pair verdict are
  # fail-closed against the wrong/absent surface (#1015 2026-12-09).
  case "$sc" in
    panel-open|panel-add|narrow)
      WAIT_SURFACE=1; EXPECT_PANEL=1; EXPECT_SURFACE="machines" ;;
  esac
  # multi-machine runs last in the default order; it needs the bridge
  # restarted after endpoints.json appears.
  if [[ "$sc" == "multi-machine" && -z "${MATRIX_MULTI_DONE:-}" ]]; then
    mkdir -p "$ISO_STATE/herdr/client"
    # Valid registry shape ({version:1, 32-hex ids}) — the previous
    # version-less payload made `herdr machine list` fail catalog
    # validation, so the unreachable-machine folder state never
    # actually materialized for either leg.
    cat >"$ISO_STATE/herdr/client/endpoints.json" <<'JSON'
{"version":1,"ssh":[{"id":"bb000000000000000000000000000001","label":"matrix-fixture","target":"matrix-fixture.invalid:22","session":"default","enabled":true}]}
JSON
    kill_tree "$BRIDGE_PID" bridge-restart || fail "bridge process reap failed"
    BRIDGE_PID=""
    STAGE="bridge-restart"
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
