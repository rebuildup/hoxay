#!/usr/bin/env bash
# Real-window smoke for the CPUI product host (issue #1014, L1a gate).
#
# Launches the actual `hoxay-cpui` binary — a real OS window, not the
# Offscreen story target — and asserts the ordered startup marks on
# stderr: app.init -> window.open -> view.firstFrame. Runs with an
# isolated, unavailable herdr endpoint and writes a JSON evidence record.
#
# Usage: scripts/window/cpui-smoke.sh [--out PATH] [--timeout-ms N]
#        [--no-build]
#
# macOS-only for now (Windows leg lands with #1007). Requires a GUI
# session — this opens a real window briefly on the current Space.
set -euo pipefail

REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

OUT="docs/design/evidence/1014-window/smoke-$(uname -s | tr 'A-Z' 'a-z')-$(uname -m).json"
TIMEOUT_MS=15000
BUILD=1
while [ $# -gt 0 ]; do
  case "$1" in
    --out) OUT="$2"; shift 2 ;;
    --timeout-ms) TIMEOUT_MS="$2"; shift 2 ;;
    --no-build) BUILD=0; shift ;;
    *) echo "unknown arg: $1" >&2; exit 2 ;;
  esac
done

if [ "$BUILD" = 1 ]; then
  ./scripts/ghostty-vt/ensure-native.sh >/dev/null
  cargo build -p ui-cpui --bin hoxay-cpui
fi
BIN="$REPO_ROOT/target/debug/hoxay-cpui"
[ -x "$BIN" ] || { echo "binary missing: $BIN" >&2; exit 1; }

PROFILE="$(mktemp -d /tmp/hoxay-cpui-smoke.XXXXXX)"
ERR_LOG="$PROFILE/stderr.log"
: > "$ERR_LOG"

# First-frame smoke needs no bridge. This path is outside herdr's socket
# layout, so the host cannot connect to the user's server or auto-start one.
SOCKET="$PROFILE/offline.sock"
env HERDR_T3_CONFIG_DIR="$PROFILE/config" HERDR_T3_STARTUP_DIAG=1 \
  XDG_CONFIG_HOME="$PROFILE/xdg-config" XDG_STATE_HOME="$PROFILE/xdg-state" \
  HERDR_SOCKET="$SOCKET" HERDR_SOCKET_PATH="$SOCKET" HERDR_CLIENT_SOCKET_PATH="$SOCKET" \
  "$BIN" >"$PROFILE/stdout.log" 2>"$ERR_LOG" &
PID=$!
cleanup() { kill "$PID" 2>/dev/null || true; wait "$PID" 2>/dev/null || true; rm -rf "$PROFILE"; }
trap cleanup EXIT

# Poll stderr for the ordered marks.
deadline=$(( $(python3 -c 'import time; print(int(time.time()*1000))') + TIMEOUT_MS ))
seen_first=0
while :; do
  if grep -q '"stage":"startup.view_firstFrame"' "$ERR_LOG" 2>/dev/null; then
    seen_first=1
    break
  fi
  if ! kill -0 "$PID" 2>/dev/null; then
    echo "FAIL: hoxay-cpui exited before view.firstFrame" >&2
    cat "$ERR_LOG" >&2
    exit 1
  fi
  now=$(python3 -c 'import time; print(int(time.time()*1000))')
  [ "$now" -lt "$deadline" ] || { echo "FAIL: timed out waiting for view.firstFrame" >&2; cat "$ERR_LOG" >&2; exit 1; }
  sleep 0.1
done

# Verify the process stays alive after its first frame.
sleep 2
kill -0 "$PID" 2>/dev/null || { echo "FAIL: process died after first frame" >&2; exit 1; }

python3 - "$ERR_LOG" "$OUT" <<'PY'
import json, re, sys, subprocess, time
err_path, out_path = sys.argv[1], sys.argv[2]
marks = []
scale = None
for line in open(err_path):
    m = re.search(r'\{"stage":"startup\.([^"]+)","ms":(\d+)\}', line)
    if m:
        stage = m.group(1)
        marks.append({"stage": stage, "ms": int(m.group(2))})
        sm = re.fullmatch(r"window_scale=([0-9.]+)", stage)
        if sm:
            scale = float(sm.group(1))
order = [m["stage"] for m in marks]
required = ["app_init", "window_open", "view_firstFrame"]
ok = all(s in order for s in required) and \
     order.index("app_init") < order.index("window_open") < order.index("view_firstFrame") and \
     scale is not None and scale > 0
try:
    sha = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
except Exception:
    sha = None
rec = {
    "kind": "cpui-window-smoke",
    "issue": 1014,
    "platform": subprocess.check_output(["uname", "-s"], text=True).strip(),
    "arch": subprocess.check_output(["uname", "-m"], text=True).strip(),
    "git_sha": sha,
    "marks": marks,
    "bridge_mode": "isolated-offline",
    "ordered": ok,
    # L1a §5 DPI contract: the real display scale factor observed at
    # first frame. `None` means the mark never arrived — a failure,
    # not a pass.
    "scale_factor": scale,
    "ts": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
}
import os
os.makedirs(os.path.dirname(out_path), exist_ok=True)
with open(out_path, "w") as f:
    json.dump(rec, f, indent=2)
    f.write("\n")
print(json.dumps({"ordered": ok, "marks": order, "out": out_path}))
sys.exit(0 if ok else 1)
PY
