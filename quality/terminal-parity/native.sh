#!/usr/bin/env bash
# Run the behavioural development workflow (issue #640, native leg #705)
# against the REAL GPUI product path: `herdr-parity-host` mounts
# `AppView::live` (BridgeHost → SessionHub → attach → TerminalView)
# under a test context and answers the corpus' JSON-lines verbs.
#
# Sibling of workflow.sh / tui.sh / packaged.sh: same safety rules
# (isolated session, machine-global lease via the watchdog,
# reap-only-what-we-spawned, never the maintainer's live session). The
# workload fixture is seeded BEFORE the host attaches — a pane the
# client owns cannot be driven with `pane run` afterwards.
#
# Usage:
#   quality/terminal-parity/native.sh [session-name] -- <command...>
#
# The command runs with HERDR_SOCKET, XDG_STATE_HOME,
# HERDR_T3_CONFIG_DIR, HERDR_T3_WORKFLOW_FIXTURE and
# HERDR_PARITY_HOST_BIN exported; the isolated session is torn down
# when it returns. With no command it runs the native workflow leg.
set -euo pipefail
REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

SESSION="${1:-ht3paritywfnative}"
if [[ "${2:-}" == "--" ]]; then
  shift 2
elif [[ $# -gt 0 ]]; then
  shift 1
fi
SOCK="$HOME/.config/herdr/sessions/$SESSION/herdr.sock"

DIAG_DIR="$(mktemp -d -t parity-native-diag)"
PIDS_FILE="$DIAG_DIR/pids.txt"
: >"$PIDS_FILE"
ISO_STATE="$(mktemp -d -t parity-native-state)"
record_pid() { echo "$1 $2" >>"$PIDS_FILE"; }

cleanup() {
  if [[ -n "${WATCHDOG_PID:-}" ]]; then
    kill "$WATCHDOG_PID" 2>/dev/null || true
  fi
  if [[ -s "$PIDS_FILE" ]]; then
    bun harness/ui/reap-cli.ts --pids-file "$PIDS_FILE" >/dev/null 2>&1 || true
  fi
  rm -rf "$ISO_STATE"
}
trap cleanup EXIT

bun harness/ui/watchdog-cli.ts \
  --budget-ms "${UI_BUDGET_RUN:-900000}" \
  --pids-file "$PIDS_FILE" \
  --diag-dir "$DIAG_DIR" \
  --label "parity-workflow native $SESSION" \
  --owner "${USER:-?}@$(hostname)" \
  --worktree "$REPO_ROOT" \
  --session "$SESSION" \
  >"$DIAG_DIR/watchdog.log" 2>&1 &
WATCHDOG_PID=$!
sleep 0.5
if ! kill -0 "$WATCHDOG_PID" 2>/dev/null; then
  cat "$DIAG_DIR/watchdog.log" >&2
  echo "native.sh: watchdog/lease failed to start" >&2
  exit 1
fi

# Isolated herdr session (never the maintainer's live session).
if ! herdr --session "$SESSION" status server 2>/dev/null | grep -q "status: running"; then
  rm -f "$SOCK"
  herdr --session "$SESSION" server >"$DIAG_DIR/herdr.log" 2>&1 &
  record_pid $! herdr-server
fi
for i in $(seq 1 60); do
  [[ -S "$SOCK" ]] && break
  sleep 0.5
done
[[ -S "$SOCK" ]] || { echo "native.sh: herdr session socket did not appear: $SOCK" >&2; exit 1; }

# The parity host is a workspace crate: build it (idempotent — a no-op
# when already fresh) so the leg never measures a stale binary.
cargo build -p herdr-parity-host --quiet
HOST_BIN="$REPO_ROOT/target/debug/herdr-parity-host"
[[ -x "$HOST_BIN" ]] || { echo "native.sh: parity host not built: $HOST_BIN" >&2; exit 1; }

# Seed the workload fixture BEFORE the host attaches.
FIXTURE_FILE="$DIAG_DIR/workflow-fixture.json"
bun quality/terminal-parity/run.ts seed-workflow --session "$SESSION" --fixture-out "$FIXTURE_FILE" >/dev/null

export HERDR_SOCKET="$SOCK" XDG_STATE_HOME="$ISO_STATE"
export HERDR_T3_CONFIG_DIR="$ISO_STATE/herdr-t3-config"
export HERDR_T3_WORKFLOW_FIXTURE="$FIXTURE_FILE"
export HERDR_PARITY_HOST_BIN="$HOST_BIN"

if [[ $# -gt 0 ]]; then
  "$@"
  exit $?
fi
# No `exec`: the EXIT trap owns the watchdog kill and the spawned-pid
# reap — replacing the shell would leak the lease and the session.
bun quality/terminal-parity/run.ts workflow --side native --session "$SESSION"
