#!/usr/bin/env bash
# Cross-scenario verification entry (issue #1767 re-audit): runs the
# #1763/#1764/#1766 leftover legs and the #1767 probes as individual,
# re-runnable commands against an isolated herdr fixture — for routine
# local runs and for candidate-time cross-verification alike. A manual
# `--ignored` report is not the deliverable; this script is.
#
# Legs (existing test inventory, no new evaluation-only release):
#   panel         right_panel_product — strict #1084 surface probe:
#                 17 right-panel surfaces classified; unimplemented
#                 surfaces must surface as explanation/loading gaps,
#                 never as operated. Needs HERDR_SOCKET + a PATH with
#                 no herdr executable (the rig asserts both).
#   last-row      live_terminal_last_row — isolated herdr + real Neovim:
#                 PTY rows/cols vs client grid at 3 viewports, last-row
#                 command-line input echo, re-attach, observe/split
#                 legs, pixel oracle for WinBar/MsgArea bands.
#   pointer       terminal_pointer suite — rendered-pixel drag-selection
#                 rig (#1763): wide-glyph edges, mixed rows, reverse
#                 drags, scrollback, scale, in-flight output.
#   remote-create workspace_create_tab_and_pane_input_stay_on_the_remote_machine
#                 (#1765/#1766 continuous scenario): delayed remote
#                 workspace.create ack/snapshot, seeded misrouting
#                 faults, tab.create, pane input on the remote link.
#   tab-create    tab_create* lib tests (#1766 re-audit): pending
#                 confirm is acked-tab-id only, fail-closed on missing
#                 id, distinct deadline expiry, no post-deadline ack
#                 resurrection, concurrent-client tab ignored.
#
# Safety: same rules as tui.sh/packaged.sh — isolated named session,
# `.hoxay-live-fixture` marker (live-session admission), machine-global
# lease via the watchdog, reap only what this run spawned, per-leg
# deadline, residue fails the run. Environment-missing legs report
# NOT_RUN — never PASS.
#
# Usage:
#   quality/terminal-parity/xscenario/live.sh [all|LEGS...] [--session NAME] [--out DIR]
#   LEGS: panel last-row pointer remote-create tab-create (default: all)
#
# Results: results.json — target SHA, per-leg status
# (pass|fail|not_run), first failure excerpt, repro command, declared
# independent expectation, duration, log path. Exit 0 only when every
# requested leg passed; 1 on any FAIL; 2 when nothing failed but at
# least one leg was NOT_RUN.
#
# `panel` is a strict #1084 product probe: while the right-panel
# surfaces stay frozen it reports every unimplemented surface as a
# gap and FAILs by design. That FAIL is the correct current report —
# candidate acceptance must not gate on all-surface operation (the
# #1767 re-audit scopes this probe to gap visualization + #1084
# linkage). Read results.json per leg; `panel` failing with the known
# gap list is expected, a *changed* gap list or an inventory/assert
# failure is a regression.
set -euo pipefail
REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)"
cd "$REPO_ROOT"

# Leg registry (names, args, deadlines, expectations) — sourced before
# argument parsing so `all` can expand it.
# shellcheck source=legs.sh
. "$(dirname -- "${BASH_SOURCE[0]}")/legs.sh"

SESSION="ht3xlive"
OUT=""
LEGS=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --session) SESSION="${2:?--session needs a name}"; shift 2 ;;
    --out) OUT="${2:?--out needs a dir}"; shift 2 ;;
    all) LEGS=($LEG_NAMES); shift ;;
    panel|last-row|pointer|remote-create|tab-create) LEGS+=("$1"); shift ;;
    *) echo "xscenario/live.sh: unknown argument: $1" >&2; exit 64 ;;
  esac
done
[[ ${#LEGS[@]} -gt 0 ]] || LEGS=($LEG_NAMES)

CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
SOCK="$CONFIG_HOME/herdr/sessions/$SESSION/herdr.sock"
DIAG_DIR="$(mktemp -d -t xscenario-diag)"
PIDS_FILE="$DIAG_DIR/pids.txt"
: >"$PIDS_FILE"
ISO_STATE="$(mktemp -d -t xscenario-state)"
EVIDENCE_DIR="$DIAG_DIR/evidence"
mkdir -p "$EVIDENCE_DIR"
[[ -n "$OUT" ]] && mkdir -p "$OUT"
RESULTS_TSV="$DIAG_DIR/results.tsv"
: >"$RESULTS_TSV"
TARGET_SHA="$(git rev-parse HEAD)"
TARGET_DIRTY="$(git status --porcelain | head -1 | wc -l | tr -d ' ')"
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

# Independent watchdog: machine-global lease + kills only recorded pids
# when the budget expires. Live legs are slow (last-row measured ~414s),
# so the default budget covers the full `all` run.
bun quality/harness/ui/watchdog-cli.ts \
  --budget-ms "${UI_BUDGET_RUN:-3600000}" \
  --pids-file "$PIDS_FILE" \
  --diag-dir "$DIAG_DIR" \
  --label "xscenario-live $SESSION" \
  --owner "${USER:-?}@$(hostname)" \
  --worktree "$REPO_ROOT" \
  --session "$SESSION" \
  >"$DIAG_DIR/watchdog.log" 2>&1 &
WATCHDOG_PID=$!
sleep 0.5
if ! kill -0 "$WATCHDOG_PID" 2>/dev/null; then
  cat "$DIAG_DIR/watchdog.log" >&2
  echo "live.sh: watchdog/lease failed to start" >&2
  exit 1
fi

# Isolated herdr session (never the maintainer's live session). Check
# the server, not the socket file — a stale socket is not a server.
if ! herdr_out="$(herdr --session "$SESSION" status server 2>/dev/null)" || ! grep -q "status: running" <<<"$herdr_out"; then
  rm -f "$SOCK"
  herdr --session "$SESSION" server >"$DIAG_DIR/herdr.log" 2>&1 &
  record_pid $! herdr-server
fi
for _ in $(seq 1 60); do
  [[ -S "$SOCK" ]] && break
  sleep 0.5
done
[[ -S "$SOCK" ]] || { echo "live.sh: herdr session socket did not appear: $SOCK" >&2; exit 1; }
# Declare the dedicated fixture so HERDR_UI_LIVE_SESSION /
# HERDR_BRIDGE_LIVE_SESSION admission accepts this session and refuses
# every other.
mkdir -p "$CONFIG_HOME/herdr/sessions/$SESSION"
touch "$CONFIG_HOME/herdr/sessions/$SESSION/.hoxay-live-fixture"

# PATH without any directory that provides a `herdr` executable — the
# panel probe asserts this so the isolated bridge cannot shell out.
scrubbed_path() {
  printf '%s' "$PATH" | tr ':' '\n' | while IFS= read -r dir; do
    if [[ -n "$dir" && ( -x "$dir/herdr" || -x "$dir/herdr.exe" ) ]]; then
      continue
    fi
    printf '%s\n' "$dir"
  done | paste -sd: -
}
PANEL_PATH="$(scrubbed_path)"

# run_leg <name> — appends one TSV row:
# name status exit duration_ms first_failure log expectation repro
run_leg() {
  local name="$1" args log repro timeout start_s pid timed_out rc duration status first_failure passed term_rc
  args="$(leg_args "$name")"
  log="$DIAG_DIR/$name.log"
  repro="cargo $args"
  timeout="$(leg_timeout "$name")"

  # Prechecks → NOT_RUN (never counted as pass).
  if [[ "$name" == last-row ]] && ! command -v nvim >/dev/null 2>&1; then
    printf '%s\tnot_run\t-\t0\t%s\t%s\t%s\t%s\n' \
      "$name" "nvim not on PATH" "$log" "$(leg_expectation "$name")" "$repro" >>"$RESULTS_TSV"
    echo "live.sh: $name NOT_RUN (nvim not on PATH)" >&2
    return 0
  fi

  local start_s=$SECONDS
  case "$name" in
    panel)
      HERDR_SOCKET="$SOCK" HERDR_SOCKET_PATH="$SOCK" PATH="$PANEL_PATH" \
        cargo $args >"$log" 2>&1 &
      ;;
    last-row)
      # Scrub ambient socket/session pointers: admission refuses any
      # ambient HERDR_SOCKET* that does not resolve to THIS fixture
      # (a maintainer's live-session pointer must never leak in).
      env -u HERDR_SOCKET -u HERDR_SOCKET_PATH -u HERDR_SESSION \
        HERDR_UI_LIVE_SESSION="$SESSION" \
        HERDR_UI_LIVE_EVIDENCE_DIR="$EVIDENCE_DIR" \
        cargo $args >"$log" 2>&1 &
      ;;
    *)
      # Mirror the normal suite env: no live-session pointers leak in.
      env -u HERDR_SOCKET -u HERDR_SOCKET_PATH -u HERDR_SESSION \
        -u HERDR_UI_LIVE_SESSION -u HERDR_UI_LIVE_EVIDENCE_DIR \
        -u HERDR_BRIDGE_LIVE_SESSION -u HERDR_BRIDGE_LIVE_MACHINE \
        cargo $args >"$log" 2>&1 &
      ;;
  esac
  pid=$!
  record_pid $pid "cargo-$name"

  timed_out=0
  while kill -0 "$pid" 2>/dev/null; do
    sleep 0.5
    if (( SECONDS - start_s > timeout )); then
      timed_out=1
      term_rc=0
      kill "$pid" 2>/dev/null || term_rc=$?
      sleep 1
      kill -9 "$pid" 2>/dev/null || term_rc=$?
      break
    fi
  done
  rc=0
  wait "$pid" 2>/dev/null || rc=$?
  duration=$(( (SECONDS - start_s) * 1000 ))

  # Prefer the probe's own gap report (the strict panel verdict lists
  # every unimplemented surface) over the generic panic/FAILED lines.
  # grep exits 1 on no match — extraction is best-effort, so it runs
  # with errexit suspended and statuses are handled explicitly.
  set +e
  first_failure="$(grep -m1 'no verified operation/readback' "$log" 2>/dev/null)"
  if [[ -z "$first_failure" ]]; then
    first_failure="$(grep -m1 -E 'panicked at|FAILED|error(\[|:)|test result: FAILED' "$log" 2>/dev/null)"
  fi
  passed="$(sed -n 's/^test result: ok\. \([0-9][0-9]*\) passed.*/\1/p' "$log" | head -1)"
  set -e
  first_failure="$(printf '%s' "$first_failure" | tr '\t\n' '  ' | cut -c1-600)"
  if [[ $timed_out -eq 1 ]]; then
    status="fail"
    [[ -z "$first_failure" ]] && first_failure="leg exceeded ${timeout}s deadline"
  elif [[ $rc -ne 0 ]]; then
    status="fail"
  elif [[ -z "$passed" || "$passed" == "0" ]]; then
    # Exit 0 with zero executed tests is NOT_RUN, not pass — an
    # environment/filter mismatch must never read as success.
    status="not_run"
    [[ -z "$first_failure" ]] && first_failure="no tests executed (filter matched nothing)"
  else
    status="pass"
  fi
  printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
    "$name" "$status" "$rc" "$duration" "$first_failure" "$log" \
    "$(leg_expectation "$name")" "$repro" >>"$RESULTS_TSV"
  echo "live.sh: $name $status (${duration}ms)" >&2
}

for leg in "${LEGS[@]}"; do
  run_leg "$leg"
done

# Structured results — target SHA, per-leg status/first-failure/repro/
# expectation. --out copies results.json next to caller evidence.
RESULTS_JSON="$DIAG_DIR/results.json"
python3 - "$RESULTS_TSV" "$RESULTS_JSON" "$TARGET_SHA" "$TARGET_DIRTY" "$SESSION" "$DIAG_DIR" <<'PY'
import json, sys, datetime
tsv, out, sha, dirty, session, diag = sys.argv[1:7]
legs = []
with open(tsv) as f:
    for line in f:
        line = line.rstrip("\n")
        if not line:
            continue
        name, status, rc, dur, fail, log, exp, repro = line.split("\t")
        legs.append({
            "name": name, "status": status,
            "exit_code": None if rc == "-" else int(rc),
            "duration_ms": int(dur),
            "first_failure": fail or None,
            "log": log, "expectation": exp, "repro": repro,
        })
doc = {
    "schema": "hoxay.xscenario/1",
    "target_sha": sha,
    "worktree_dirty": dirty != "0",
    "session": session,
    "finished_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
    "legs": legs,
    "diag_dir": diag,
}
with open(out, "w") as f:
    json.dump(doc, f, indent=2, ensure_ascii=False)
    f.write("\n")
fails = [l["name"] for l in legs if l["status"] == "fail"]
nots = [l["name"] for l in legs if l["status"] == "not_run"]
print("legs: %d pass=%d fail=%s not_run=%s" % (
    len(legs), sum(l["status"] == "pass" for l in legs),
    fails or "-", nots or "-"))
sys.exit(1 if fails else (2 if nots else 0))
PY
rc=$?
if [[ -n "$OUT" ]]; then
  cp "$RESULTS_JSON" "$OUT/results.json"
fi
echo "live.sh: results: $RESULTS_JSON" >&2
exit $rc
