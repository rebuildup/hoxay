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
  local rc=0
  if [[ -n "${WATCHDOG_PID:-}" ]]; then
    kill "$WATCHDOG_PID" 2>/dev/null \
      || printf 'warn: could not stop watchdog pid %s\n' "$WATCHDOG_PID" >&2
  fi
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
  rm -rf "$ISO_STATE"
  return "$rc"
}
trap 'rc=$?; if ! cleanup && [[ $rc -eq 0 ]]; then rc=1; fi; exit $rc' EXIT

bun quality/harness/ui/watchdog-cli.ts \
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
if ! herdr_out="$(herdr --session "$SESSION" status server 2>/dev/null)" || ! grep -q "status: running" <<<"$herdr_out"; then
  rm -f "$SOCK"
  herdr --session "$SESSION" server >"$DIAG_DIR/herdr.log" 2>&1 &
  record_pid $! herdr-server
fi
for _ in $(seq 1 60); do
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
#
# NATIVE_LEG selects which native leg this wrapper runs:
#   workflow (default) — the behavioural development corpus
#   soak              — the sustained-use leg (stability.long-run)
# Both drive the same product host over the same isolated session.
NATIVE_LEG="${NATIVE_LEG:-workflow}"
case "$NATIVE_LEG" in
  workflow)
    bun quality/terminal-parity/run.ts workflow --side native --session "$SESSION"
    ;;
  soak)
    # The soak fixture is the same shape the workflow leg seeds; the
    # soak drives workspace switches instead of the development corpus.
    bun quality/terminal-parity/run.ts seed --session "$SESSION" --fixture-out "$DIAG_DIR/soak-fixture.json" >/dev/null
    bun quality/terminal-parity/run.ts soak-native --session "$SESSION" \
      --fixture "$DIAG_DIR/soak-fixture.json" \
      --duration-ms "${SOAK_DURATION_MS:-600000}" --interval-ms "${SOAK_INTERVAL_MS:-5000}"
    ;;
  *)
    echo "native.sh: NATIVE_LEG must be workflow or soak, got '$NATIVE_LEG'" >&2
    exit 2
    ;;
esac
