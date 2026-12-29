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

if [[ "$SESSION" == default || ! "$SESSION" =~ ^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$ ]]; then
  echo "live.sh: invalid fixture session" >&2
  exit 64
fi
existing="${XDG_CONFIG_HOME:-$HOME/.config}/herdr/sessions/$SESSION"
if [[ -e "$existing" || -L "$existing" ]]; then
  echo "live.sh: refusing existing session: $SESSION" >&2
  exit 1
fi
# Linked checkout names can push the fixture beyond the Unix socket limit.
# Use the management checkout's scratch root, still unique per invocation.
common_dir="$(git rev-parse --path-format=absolute --git-common-dir)"
runs="$REPO_ROOT/.tmp/runs"
if [[ "$common_dir" == */.git ]]; then
  runs="${common_dir%/.git}/.tmp/runs"
fi
mkdir -p "$runs"
DIAG_DIR="$(mktemp -d "$runs/x.XXXXXX")"
PIDS_FILE="$DIAG_DIR/pids.txt"
: >"$PIDS_FILE"
ISO_STATE="$DIAG_DIR/f"
SOCK="$ISO_STATE/herdr/sessions/$SESSION/herdr.sock"
if (( $(printf '%s' "$SOCK" | wc -c) >= 104 )); then
  echo "live.sh: fixture socket path too long: $SOCK" >&2
  exit 64
fi
EVIDENCE_DIR="$DIAG_DIR/evidence"
mkdir -p "$EVIDENCE_DIR"
[[ -n "$OUT" ]] && mkdir -p "$OUT"
RESULTS_TSV="$DIAG_DIR/results.tsv"
: >"$RESULTS_TSV"
TARGET_SHA="$(git rev-parse HEAD)"
TARGET_DIRTY="$(git status --porcelain | wc -l | tr -d ' ')"
record_pid() { echo "$1 $2" >>"$PIDS_FILE"; }
LEASE="${UI_VERIFY_STATE_DIR:-${XDG_STATE_HOME:-$HOME/.local/state}}/herdr-t3/ui-verify.lease.json"
GROUP="$DIAG_DIR/leg.pgid"
cause=""

running_job() {
  jobs -pr > "$DIAG_DIR/jobs"
  grep -Fxq "$1" "$DIAG_DIR/jobs"
}

cleanup() {
  local rc=0
  [[ ! -e "$GROUP" ]] || rc=1
  if [[ -s "$PIDS_FILE" ]] && running_job "$SERVER_PID"; then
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
  if [[ -n "${WATCHDOG_PID:-}" ]]; then
    if running_job "$WATCHDOG_PID"; then
      kill "$WATCHDOG_PID" 2>/dev/null || rc=1
    else
      rc=1
    fi
    wait "$WATCHDOG_PID" || rc=1
  fi
  if [[ $rc -eq 0 && -d "$ISO_STATE" ]]; then
    rm -rf "$ISO_STATE" || rc=1
  fi
  return "$rc"
}
finish() {
  local original=$? teardown=pass rc=0
  trap - EXIT
  if [[ $original -ne 0 && -z "$cause" ]]; then cause="runner exited $original"; fi
  cleanup || teardown=fail
  write_results "$teardown" || rc=$?
  exit "$rc"
}

write_results() {
  local teardown="$1" rc=0
  local RESULTS_JSON="$DIAG_DIR/results.json"
  python3 - "$RESULTS_TSV" "$RESULTS_JSON" "$TARGET_SHA" "$TARGET_DIRTY" "$SESSION" "$DIAG_DIR" "$teardown" "$cause" "${LEGS[@]}" <<'PY' || rc=$?
import json, sys, datetime
tsv, out, sha, dirty, session, diag, teardown, cause, *requested = sys.argv[1:]
legs = []
with open(tsv) as f:
    for line in f:
        name, status, rc, dur, fail, log, exp, repro = line.rstrip("\n").split("\t")
        legs.append({
            "name": name, "status": status,
            "exit_code": None if rc == "-" else int(rc),
            "duration_ms": int(dur),
            "first_failure": fail or None,
            "log": log, "expectation": exp, "repro": repro,
        })
for name in requested[len(legs):]:
    cause = cause or "incomplete run"
    legs.append(dict(name=name, status="not_run", exit_code=None, duration_ms=0,
                     first_failure=cause, log=None, expectation=None, repro=None))
fails = [l["name"] for l in legs if l["status"] == "fail"]
nots = [l["name"] for l in legs if l["status"] == "not_run"]
rc = 1 if cause or fails or teardown == "fail" else (2 if nots else 0)
doc = {
    "schema": "hoxay.xscenario/1",
    "target_sha": sha,
    "worktree_dirty": dirty != "0",
    "session": session,
    "finished_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
    "legs": legs, "cause": cause or None,
    "teardown": teardown,
    "exit_code": rc,
    "diag_dir": diag,
}
with open(out, "w") as f:
    json.dump(doc, f, indent=2, ensure_ascii=False)
    f.write("\n")
print("legs: %d pass=%d fail=%s not_run=%s" % (
    len(legs), sum(l["status"] == "pass" for l in legs),
    fails or "-", nots or "-"))
sys.exit(rc)
PY
  [[ -s "$RESULTS_JSON" ]] || return 1
  if [[ -n "$OUT" ]]; then cp "$RESULTS_JSON" "$OUT/results.json" || return 1; fi
  echo "live.sh: results: $RESULTS_JSON" >&2
  return "$rc"
}
trap finish EXIT
trap 'cause="runner interrupted"; exit 1' INT TERM HUP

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
lease_acquired() {
  running_job "$WATCHDOG_PID" && [[ -f "$LEASE" ]] &&
    grep -Eq "\"pid\": *${WATCHDOG_PID}," "$LEASE" &&
    grep -Fq "[watchdog] lease acquired:" "$DIAG_DIR/watchdog.log"
}
for _ in {1..60}; do
  lease_acquired && break
  kill -0 "$WATCHDOG_PID" 2>/dev/null || break
  sleep 0.1
done
if ! lease_acquired; then
  cat "$DIAG_DIR/watchdog.log" >&2
  echo "live.sh: watchdog/lease failed to start" >&2
  exit 1
fi

# Keep the watchdog's lease machine-global; only the fixture and its
# clients inherit the private config and state roots.
mkdir "$ISO_STATE"
unset HERDR_SOCKET HERDR_SOCKET_PATH HERDR_CLIENT_SOCKET_PATH HERDR_SESSION
unset HERDR_UI_LIVE_SESSION HERDR_BRIDGE_LIVE_SESSION HERDR_BRIDGE_LIVE_MACHINE
export XDG_CONFIG_HOME="$ISO_STATE" XDG_STATE_HOME="$ISO_STATE/state"
export HERDR_CONFIG_PATH="$ISO_STATE/herdr/config.toml" HERDR_DISABLE_SOUND=1
herdr --session "$SESSION" server >"$DIAG_DIR/herdr.log" 2>&1 &
SERVER_PID=$!
record_pid "$SERVER_PID" herdr-server
for _ in $(seq 1 60); do
  kill -0 "$SERVER_PID" 2>/dev/null || break
  [[ -S "$SOCK" ]] && break
  sleep 0.5
done
[[ -S "$SOCK" && ! -L "$SOCK" ]] && kill -0 "$SERVER_PID" && lease_acquired ||
  { cause="owned fixture unavailable"; echo "live.sh: $cause: $SOCK" >&2; exit 1; }
# Declare the dedicated fixture so HERDR_UI_LIVE_SESSION /
# HERDR_BRIDGE_LIVE_SESSION admission accepts this session and refuses
# every other.
(set -C; printf '%s\n' "$SERVER_PID" > "${SOCK%/*}/.hoxay-live-fixture")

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
  local name="$1" args log repro timeout start_s rc=0 duration status first_failure passed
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
  local runner=(bun quality/terminal-parity/xscenario/leg.ts run "$GROUP" "$LEASE" "$WATCHDOG_PID" "$SOCK" "$SERVER_PID" "$timeout")
  case "$name" in
    panel)
      HERDR_SOCKET="$SOCK" HERDR_SOCKET_PATH="$SOCK" PATH="$PANEL_PATH" \
        "${runner[@]}" $args >"$log" 2>&1 || rc=$?
      ;;
    last-row)
      # Scrub ambient socket/session pointers: admission refuses any
      # ambient HERDR_SOCKET* that does not resolve to THIS fixture
      # (a maintainer's live-session pointer must never leak in).
      env -u HERDR_SOCKET -u HERDR_SOCKET_PATH -u HERDR_SESSION \
        HERDR_UI_LIVE_SESSION="$SESSION" \
        HERDR_UI_LIVE_EVIDENCE_DIR="$EVIDENCE_DIR" \
        "${runner[@]}" $args >"$log" 2>&1 || rc=$?
      ;;
    *)
      # Mirror the normal suite env: no live-session pointers leak in.
      env -u HERDR_SOCKET -u HERDR_SOCKET_PATH -u HERDR_SESSION \
        -u HERDR_UI_LIVE_SESSION -u HERDR_UI_LIVE_EVIDENCE_DIR \
        -u HERDR_BRIDGE_LIVE_SESSION -u HERDR_BRIDGE_LIVE_MACHINE \
        "${runner[@]}" $args >"$log" 2>&1 || rc=$?
      ;;
  esac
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
  if [[ $rc -ne 0 ]]; then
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

require_fixture() {
  lease_acquired || { cause="lease lost"; exit 1; }
  running_job "$SERVER_PID" && [[ -S "$SOCK" && ! -L "$SOCK" ]] &&
    grep -Fxq "$SERVER_PID" "${SOCK%/*}/.hoxay-live-fixture" ||
    { cause="fixture lost"; exit 1; }
  [[ ! -e "$GROUP" ]] || { cause="leg group not retired"; exit 1; }
}

for leg in "${LEGS[@]}"; do
  require_fixture
  run_leg "$leg"
  require_fixture
done
