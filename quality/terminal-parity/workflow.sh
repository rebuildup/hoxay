#!/usr/bin/env bash
# Run the behavioural development workflow (issue #640) against one
# client. Sibling of tui.sh / packaged.sh: same safety rules (isolated
# session, machine-global lease via the watchdog, reap-only-what-we-
# spawned, never the maintainer's live session), but the workload is the
# real one — a Neovim edit, scrollback reading, several agents, a
# blocked agent, workspace detours and a client restart.
#
# Usage:
#   quality/terminal-parity/workflow.sh tui [session-name] -- <command...>
#   quality/terminal-parity/workflow.sh gui <app-path> [session-name] -- <command...>
#
# The gui leg starts the packaged app *after* the workload fixture is
# seeded: a pane the client owns cannot be driven with `pane run`
# afterwards.
set -euo pipefail
REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

MODE="${1:?usage: workflow.sh <tui|gui> [app-path] [session-name] -- <command...>}"
shift

APP_PATH=""
if [[ "$MODE" == "gui" ]]; then
  APP_PATH="${1:?the gui leg needs the packaged app path}"
  shift
fi
SESSION="${1:-ht3paritywf$MODE}"
if [[ "${2:-}" == "--" ]]; then
  shift 2
else
  shift 1
fi
SOCK="$HOME/.config/herdr/sessions/$SESSION/herdr.sock"

DIAG_DIR="$(mktemp -d -t parity-workflow-diag)"
PIDS_FILE="$DIAG_DIR/pids.txt"
: >"$PIDS_FILE"
ISO_STATE="$(mktemp -d -t parity-workflow-state)"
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
  --label "parity-workflow $MODE $SESSION" \
  --owner "${USER:-?}@$(hostname)" \
  --worktree "$REPO_ROOT" \
  --session "$SESSION" \
  >"$DIAG_DIR/watchdog.log" 2>&1 &
WATCHDOG_PID=$!
sleep 0.5
if ! kill -0 "$WATCHDOG_PID" 2>/dev/null; then
  cat "$DIAG_DIR/watchdog.log" >&2
  echo "workflow.sh: watchdog/lease failed to start" >&2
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
[[ -S "$SOCK" ]] || { echo "workflow.sh: herdr session socket did not appear: $SOCK" >&2; exit 1; }

export HERDR_SOCKET="$SOCK" XDG_STATE_HOME="$ISO_STATE"

if [[ "$MODE" == "gui" ]]; then
  # Seed the workload fixture BEFORE the app attaches.
  FIXTURE_FILE="$DIAG_DIR/workflow-fixture.json"
  bun quality/terminal-parity/run.ts seed-workflow --session "$SESSION" --fixture-out "$FIXTURE_FILE" >/dev/null

  free_port() {
    python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()'
  }
  CDP_PORT="${CDP_PORT:-$(free_port)}"
  APP_BIN="$APP_PATH/Contents/MacOS/$(basename "$APP_PATH" .app)"
  [[ -x "$APP_BIN" ]] || { echo "workflow.sh: not executable: $APP_BIN" >&2; exit 1; }
  APP_SPAWN_MS="$(python3 -c 'import time; print(int(time.time()*1000))')"
  HERDR_SOCKET="$SOCK" HERDR_T3_PROFILE=dev XDG_STATE_HOME="$ISO_STATE" \
    HERDR_T3_APP_SPAWN_MS="$APP_SPAWN_MS" \
    "$APP_BIN" --remote-debugging-port="$CDP_PORT" >"$DIAG_DIR/app.log" 2>&1 &
  record_pid $! hoxay
  for _ in $(seq 1 80); do
    curl -sf "http://127.0.0.1:$CDP_PORT/json/version" >/dev/null && break
    sleep 0.5
  done
  curl -sf "http://127.0.0.1:$CDP_PORT/json/version" >/dev/null || {
    echo "workflow.sh: the app never exposed CDP" >&2
    exit 1
  }
  export CDP_PORT HERDR_T3_WORKFLOW_FIXTURE="$FIXTURE_FILE"
fi

if [[ $# -gt 0 ]]; then
  "$@"
  exit $?
fi
