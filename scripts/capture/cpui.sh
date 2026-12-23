#!/usr/bin/env bash
# Capture the REAL CPUI product window (`hoxay-cpui`) as pixels for
# visual-parity evidence (the #1015 L1b re-acceptance leg). Under
# ADR-0043/#1309 the acceptance comparator is the applicable Pen frame
# export (docs/design/cpui/pen-canonical.md §10, scripts/pen/export.sh);
# Electron captures remain same-state regression references only.
# Mirrors scripts/gpui/capture.sh: same isolated herdr session fixture,
# same watchdog/lease discipline, same occlusion-proof `-l<windowid>`
# capture.
#
#   isolated herdr session (same fixture as scripts/electron/ui.sh)
#     -> cargo build -p ui-cpui --bin hoxay-cpui -> real window 1440x900
#     -> raise/verify frontmost -> screencapture -L windowid -> PNG
#
# Why OS-level capture: pixels only exist on a real presented window;
# occluded windows can stop issuing frames, so the raise step is part of
# the contract, not best-effort.
#
# Usage: scripts/capture/cpui.sh [outDir]
#   outDir default: docs/design/evidence/cpui
#   env: UI_SESSION (default ht3cpui — the dedicated fixture session),
#        HERDR_SOCKET (optional: reuse a running isolated session; must
#        resolve under sessions/<UI_SESSION>/ or the run refuses),
#        CPUI_SETTLE_MS (default 4000 — frames + first paint),
#        CPUI_READY_TIMEOUT_MS (default 20000 — max wait for the app's
#        first-terminal-paint marker before capturing anyway),
#        CPUI_SURFACE_TIMEOUT_MS (default 45000 — max wait for the
#        right-panel surface's first non-loading props; plugin call
#        chains can exceed the paint budget on cold starts),
#        CPUI_APP_BIN (skip the cargo build; use a prebuilt binary),
#        UI_BUDGET_RUN / UI_LEASE_FILE (watchdog/lease, same as
#        ui-electron.sh).
set -euo pipefail
REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

OUT="${1:-docs/design/evidence/cpui}"
SESSION="${UI_SESSION:-ht3cpui}"
SOCK="${HERDR_SOCKET:-$HOME/.config/herdr/sessions/$SESSION/herdr.sock}"
SETTLE_MS="${CPUI_SETTLE_MS:-4000}"
# Content-readiness gate (#1015): the app writes this file on the first
# terminal text paint (HOXAY_CPUI_READY_FILE); the shot loop polls it so
# a slow attach/paint cannot produce an empty-terminal capture. The
# timeout is a warning, not a failure — scenarios without painted
# terminal text still capture after the budget.
READY_TIMEOUT_MS="${CPUI_READY_TIMEOUT_MS:-20000}"
# Scenario matrix support (#1015 §2.6): CPUI_SCENARIO names the shot
# files, CPUI_KEEP_FIXTURE=1 reuses the already-seeded session
# (workspace/pane mutations are the caller's job), CPUI_UI_STATE_JSON
# points at a flat key→JSON-value map merged into the app's
# hoxay-cpui-ui-state.json before launch, CPUI_WINDOW_SIZE=WxH feeds
# HOXAY_CPUI_WINDOW_SIZE (narrow-viewport legs).
SCENARIO="${CPUI_SCENARIO:-settled}"
UI_STATE_JSON="${CPUI_UI_STATE_JSON:-}"
KEEP_FIXTURE="${CPUI_KEEP_FIXTURE:-0}"
# CPUI_DRIVE points at a drive.swift command file (move/click/rclick/
# key/keys/wait, window-relative coords) replayed through real CGEvents
# after the window is up and before the shots — the real-input route for
# overlay/menu/hover Pen frames (#1474 C3) and C4 operation proofs.
DRIVE_FILE="${CPUI_DRIVE:-}"
WIN_SIZE_ENV=()
[[ -n "${CPUI_WINDOW_SIZE:-}" ]] && WIN_SIZE_ENV=("HOXAY_CPUI_WINDOW_SIZE=$CPUI_WINDOW_SIZE")

# --- isolation guard (verify-guard equivalent) -------------------------
case "$SOCK" in
  *"/sessions/$SESSION/"*) ;;
  *)
    echo "capture-cpui: HERDR_SOCKET '$SOCK' is not the isolated session '$SESSION'" >&2
    echo "capture-cpui: use the default socket or set UI_SESSION to the session that owns it" >&2
    exit 1
    ;;
esac
command -v screencapture >/dev/null || { echo "capture-cpui: screencapture missing (macOS only)" >&2; exit 1; }
command -v osascript >/dev/null || { echo "capture-cpui: osascript missing" >&2; exit 1; }
HERDR_CLI="$(command -v herdr)" || { echo "capture-cpui: herdr missing" >&2; exit 1; }
[[ "$(uname -s)" == "Darwin" ]] || { echo "capture-cpui: macOS leg only" >&2; exit 1; }

DIAG_DIR="$(mktemp -d -t cpui-capture-diag)"
PIDS_FILE="$DIAG_DIR/pids.txt"
: >"$PIDS_FILE"
# CPUI_XDG_STATE_HOME lets the matrix driver share one isolated state
# dir across legs (endpoints.json machine registry must match the
# Electron leg's bridge); default stays a fresh mktemp dir.
ISO_STATE="${CPUI_XDG_STATE_HOME:-$(mktemp -d -t cpui-capture-state)}"
HERDR_LOG="$DIAG_DIR/herdr.log"
APP_LOG="$DIAG_DIR/hoxay-cpui.log"
READY_FILE="$DIAG_DIR/cpui-terminal-painted"
SURFACE_READY_FILE="$DIAG_DIR/cpui-surface-settled"
SURFACE_STATE_FILE="$DIAG_DIR/cpui-surface-state.jsonl"
SURFACE_WAIT_FILE="$DIAG_DIR/cpui-surface-wait.txt"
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
  if [[ -z "${CPUI_XDG_STATE_HOME:-}" ]]; then rm -rf "$ISO_STATE"; fi
  return "$rc"
}
trap 'rc=$?; if ! cleanup && [[ $rc -eq 0 ]]; then rc=1; fi; exit $rc' EXIT
fail() {
  echo "capture-cpui: $*" >&2
  echo "diagnostics kept at: $DIAG_DIR" >&2
  exit 1
}

# CPUI_SKIP_LEASE=1 is used by capture-shell-matrix.sh, which holds the
# machine-global lease for the whole matrix run; the per-leg watchdog still
# enforces this leg's budget and reaps only this leg's recorded pids.
LEASE_ARGS=()
if [[ "${CPUI_SKIP_LEASE:-0}" == "1" ]]; then
  LEASE_ARGS=(--no-lease)
elif [[ -n "${UI_LEASE_FILE:-}" ]]; then
  LEASE_ARGS=(--lease-file "$UI_LEASE_FILE")
fi
bun quality/harness/ui/watchdog-cli.ts \
  --budget-ms "${UI_BUDGET_RUN:-600000}" \
  --pids-file "$PIDS_FILE" \
  --diag-dir "$DIAG_DIR" \
  --label "capture-cpui $SESSION" \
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
# same seed scripts/electron/ui.sh / capture-gpui.sh install so all
# three product captures compare the same underlying state.
# CPUI_KEEP_FIXTURE=1 skips the re-seed for scenario-matrix runs that
# mutate the shared fixture between captures.
if [[ "$KEEP_FIXTURE" != "1" ]]; then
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
fi

# --- build + launch the real CPUI window --------------------------------
# CPUI_APP_BIN overrides the build entirely — the matrix driver points
# at a binary built from a clean worktree while the main checkout has
# unrelated in-flight Rust edits.
if [[ -n "${CPUI_APP_BIN:-}" ]]; then
  APP_BIN="$CPUI_APP_BIN"
  [[ -x "$APP_BIN" ]] || fail "CPUI_APP_BIN not executable: $APP_BIN"
else
  ./scripts/ghostty-vt/ensure-native.sh >/dev/null
  cargo build -p ui-cpui --bin hoxay-cpui --quiet || fail "cargo build -p ui-cpui --bin hoxay-cpui failed"
  APP_BIN="$REPO_ROOT/target/debug/hoxay-cpui"
  [[ -x "$APP_BIN" ]] || fail "hoxay-cpui not built: $APP_BIN"
fi

# Optional persisted UI state (sidebar open flag, right-panel scope
# map, …) seeded before launch — the CPUI analogue of the Electron
# leg's localStorage injection. File format: flat key→JSON value,
# exactly the hoxay-cpui-ui-state.json document shape.
if [[ -n "$UI_STATE_JSON" ]]; then
  [[ -f "$UI_STATE_JSON" ]] || fail "CPUI_UI_STATE_JSON not found: $UI_STATE_JSON"
  mkdir -p "$ISO_STATE/herdr-t3-config"
  python3 - "$UI_STATE_JSON" "$ISO_STATE/herdr-t3-config/hoxay-cpui-ui-state.json" <<'PY' || fail "UI state seed failed"
import json, sys
src, dst = sys.argv[1], sys.argv[2]
data = json.load(open(src))
assert isinstance(data, dict), "UI state seed must be a flat JSON object"
json.dump(data, open(dst, "w"))
PY
fi

env HERDR_T3_CONFIG_DIR="$ISO_STATE/herdr-t3-config" HERDR_T3_STARTUP_DIAG=0 \
  "$APP_BIN" --diagnose >"$DIAG_DIR/app-identity.json" 2>>"$DIAG_DIR/identity.log" || fail "could not read CPUI binary identity"
# Record the OS build in the observation identity so OS-owned chrome
# proofs (#1494) can be bound to the same build mechanically.
OS_BUILD="$(sw_vers -buildVersion 2>/dev/null)" || OS_BUILD=""
OS_BUILD="$OS_BUILD" python3 - "$DIAG_DIR/app-identity.json" <<'PY' || fail "could not annotate capture identity"
import json, os, sys
path = sys.argv[1]
data = json.load(open(path))
build = os.environ.get("OS_BUILD", "")
if build:
    data["osBuild"] = build
json.dump(data, open(path, "w"))
PY
CAPTURE_ID="$(uuidgen | tr -d '-')" || fail "could not allocate a CPUI capture ID"
PROFILE_LOG="$ISO_STATE/herdr-t3-config/logs/hoxay-cpui.log"

env HERDR_SOCKET="$SOCK" \
XDG_STATE_HOME="$ISO_STATE" \
HERDR_T3_CONFIG_DIR="$ISO_STATE/herdr-t3-config" \
HERDR_T3_STARTUP_DIAG=1 \
HOXAY_CPUI_CAPTURE_ID="$CAPTURE_ID" \
HOXAY_CPUI_READY_FILE="$READY_FILE" \
HOXAY_CPUI_SURFACE_READY_FILE="$SURFACE_READY_FILE" \
HOXAY_CPUI_SURFACE_STATE_FILE="$SURFACE_STATE_FILE" \
${WIN_SIZE_ENV[@]+"${WIN_SIZE_ENV[@]}"} \
"$APP_BIN" >"$APP_LOG" 2>&1 &
APP_PID=$!
record_pid "$APP_PID" hoxay-cpui
# AX and WindowServer must both resolve the process this run launched.
# Matching by executable name can select another running hoxay window.
echo "APP_PID=$APP_PID BIN=$APP_BIN" >"$DIAG_DIR/app-pids.txt"

# Settle for frames + first paint + bridge connect, then verify the
# process is still alive before raising.
sleep "$(python3 -c "print($SETTLE_MS/1000)")"
kill -0 "$APP_PID" 2>/dev/null || fail "hoxay-cpui exited during settle; log: $APP_LOG"

# Raise via AXUIElement — System Events does not register bare
# executables (`cpui::Options::new("hoxay")` has no bundle identity),
# but the AX application element works on any pid with windows
# (same mechanism as scripts/verify/probes/cpui-macos.swift).
ax_raise() {
  kill -0 "$APP_PID" 2>/dev/null || fail "hoxay-cpui exited before AX raise; log: $APP_LOG"
  AX_PID="$APP_PID" swift - <<'SWIFT' || echo "capture-cpui: warning — AX raise failed (Accessibility permission?)" >&2
import Cocoa
import ApplicationServices
let pid = pid_t(ProcessInfo.processInfo.environment["AX_PID"]!)!
// Pull the app (and all its windows) onto the active Space first —
// AXFrontmost alone can leave the window listed only off-screen when
// the app was last active on another Space.
if let running = NSRunningApplication(processIdentifier: pid) {
    running.activate(options: [.activateAllWindows])
}
let app = AXUIElementCreateApplication(pid)
AXUIElementSetAttributeValue(app, "AXFrontmost" as CFString, true as CFTypeRef)
AXUIElementSetAttributeValue(app, "AXMain" as CFString, true as CFTypeRef)
var winRef: CFTypeRef?
if AXUIElementCopyAttributeValue(app, kAXWindowsAttribute as CFString, &winRef) == .success,
   let win = (winRef as? [AXUIElement])?.first {
    AXUIElementPerformAction(win, kAXRaiseAction as CFString)
}
SWIFT
}
ax_raise || printf 'warn: ax_raise failed\n' >&2
sleep 1

mkdir -p "$OUT"
# Occlusion-proof capture: `-l<windowid>` grabs only the hoxay-cpui
# window surface — immune to overlapping windows from other apps.
# The window can take a moment to become on-screen/listed under load;
# retry briefly before failing.
WIN_ID=""
for _ in $(seq 1 12); do
  # Largest layer-0 window owned by the app, on- or off-screen —
  # `screencapture -l` reads the window server's surface, which stays
  # live for windows parked on another Space, and the on-screen filter
  # made captures flaky whenever the active Space differed. The product
  # window dwarfs accessory surfaces, and list order is not stable.
  WIN_ID="$(swift - "$APP_PID" <<'SWIFT' | head -1
import CoreGraphics
import Foundation
guard CommandLine.arguments.count > 1, let pid = Int(CommandLine.arguments[1]) else { exit(2) }
let list = CGWindowListCopyWindowInfo(.excludeDesktopElements, kCGNullWindowID) as! [[String: Any]]
var best = (id: 0, area: 0)
for w in list {
  guard (w["kCGWindowOwnerPID"] as? Int) == pid,
    (w["kCGWindowLayer"] as? Int) == 0,
    let id = w["kCGWindowNumber"] as? Int,
    let b = w["kCGWindowBounds"] as? [String: Any],
    let bw = b["Width"] as? Double, let bh = b["Height"] as? Double
  else { continue }
  let area = Int(bw * bh)
  if area > best.area { best = (id, area) }
}
if best.id != 0 { print(best.id) }
SWIFT
)"
  [[ "$WIN_ID" =~ ^[0-9]+$ ]] && break
  # The window can exist but stay off-screen (other Space / not raised);
  # re-raise and re-probe rather than only sleeping longer.
  ax_raise || printf 'warn: ax_raise failed\n' >&2
  sleep 1
done
if [[ ! "$WIN_ID" =~ ^[0-9]+$ ]]; then
  # Dump the launched process's windows to diagnose visibility and PID resolution.
  {
    echo "APP_PID=$APP_PID"
    AX_PID="$APP_PID" swift - <<'SWIFT' 2>&1 || printf 'warn: window probe failed\n'
import CoreGraphics
import Foundation
let pid = pid_t(ProcessInfo.processInfo.environment["AX_PID"]!)!
for (label, opts) in [
  ("onScreen", CGWindowListOption.optionOnScreenOnly.union(.excludeDesktopElements)),
  ("all", CGWindowListOption.excludeDesktopElements),
] {
  let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as! [[String: Any]]
  for w in list where ((w["kCGWindowOwnerPID"] as? Int) ?? -1) == Int(pid) {
    print("\(label) layer=\(w["kCGWindowLayer"] ?? -1) num=\(w["kCGWindowNumber"] ?? -1) name=\(w["kCGWindowName"] ?? "") bounds=\(w["kCGWindowBounds"] ?? [:])")
  }
}
SWIFT
  } >"$DIAG_DIR/window-probe.log" 2>&1 || printf 'warn: window probe block failed\n' >&2
  fail "could not resolve hoxay-cpui window id (probe log: $DIAG_DIR/window-probe.log)"
fi
shot() {
  local name="$1"
  kill -0 "$APP_PID" 2>/dev/null || fail "hoxay-cpui exited before capture; log: $APP_LOG"
  local image="$OUT/$name.png"
  local samples="$DIAG_DIR/window-samples.json"
  local fixture_before="$DIAG_DIR/$name.fixture-before.json"
  local fixture_after="$DIAG_DIR/$name.fixture-after.json"
  local fixture_session=""
  local frame_before="$DIAG_DIR/$name.frame-before.jsonl"
  local frame_after="$DIAG_DIR/$name.frame-after.jsonl"
  rm -f "$image.json"
  bun scripts/visual/capture/observation.ts fixture "$SOCK" "$SESSION" "$HERDR_CLI" >"$fixture_before" || echo "capture-cpui: fixture read failed before $name" >&2
  # grep exits 1 when the profile log has no frames for this capture id;
  # an empty slice is the expected pre-capture state. Any other failure
  # (missing log, rc 2) still aborts via the [[ $? -eq 1 ]] guard.
  grep -F "$CAPTURE_ID" "$PROFILE_LOG" >"$frame_before" 2>/dev/null || [[ $? -eq 1 ]]
  swift scripts/capture/window-shot.swift "$APP_PID" "$WIN_ID" "$image" >"$samples" || fail "window capture failed for $name"
  grep -F "$CAPTURE_ID" "$PROFILE_LOG" >"$frame_after" 2>/dev/null || [[ $? -eq 1 ]]
  bun scripts/visual/capture/observation.ts fixture "$SOCK" "$SESSION" "$HERDR_CLI" >"$fixture_after" || echo "capture-cpui: fixture read failed after $name" >&2
  if [[ -s "$fixture_before" && -s "$fixture_after" ]]; then
    fixture_session="$SESSION"
  fi
  bun scripts/visual/capture/observation.ts "$image" "$DIAG_DIR/app-identity.json" "$samples" \
    "$fixture_session" "$fixture_before" "$fixture_after" "$CAPTURE_ID" "$APP_PID" "$frame_before" "$frame_after" \
    || fail "capture observation failed for $name"
  echo "captured $OUT/$name.png"
}

# Wait for the first terminal text paint before the first shot — the
# fixed settle can elapse before attach data reaches the surface
# (observed as an empty-terminal capture flake). The window-id probe
# above already overlaps this wait, so healthy runs add ~0 latency.
ready_deadline=$((SECONDS + READY_TIMEOUT_MS / 1000 + 1))
while [[ ! -f "$READY_FILE" ]]; do
  if ! kill -0 "$APP_PID" 2>/dev/null; then
    fail "hoxay-cpui exited before terminal paint; log: $APP_LOG"
  fi
  if (( SECONDS >= ready_deadline )); then
    echo "capture-cpui: warning — no terminal paint marker within ${READY_TIMEOUT_MS}ms; capturing anyway" >&2
    break
  fi
  sleep 0.25
done

# Real-input drive (#1474): replay the scenario's gesture script through
# CGEvents at window-relative coordinates, then let the UI settle before
# the first shot. Menus/hover states persist because the cursor stays
# where the script left it.
if [[ -n "$DRIVE_FILE" ]]; then
  [[ -f "$DRIVE_FILE" ]] || fail "CPUI_DRIVE not found: $DRIVE_FILE"
  swift scripts/capture/drive.swift "$APP_PID" "$DRIVE_FILE" \
    || fail "drive script failed: $DRIVE_FILE"
  sleep "$(python3 -c "print(${CPUI_DRIVE_SETTLE_MS:-1500}/1000)")"
fi

shot "01-${SCENARIO}-initial"

# Panel-surface settle (CPUI_WAIT_SURFACE=1, set by the matrix driver
# for scenarios whose right panel is open): the surface-ready file is
# written when the visible plugin surface first reports a non-loading
# status — the same contract as the Electron leg's settle waitFor, so
# neither leg photographs a `loading …` transient.
if [[ "${CPUI_WAIT_SURFACE:-}" == "1" ]]; then
  # Plugin surface chains (plugin_list → capability → list) queue behind
  # the bridge op pool and can exceed the terminal-paint budget on cold
  # starts — observed >20s stalls that captured `loading …` frames.
  # The wait outcome is recorded for the pair manifest: `settled` vs
  # `timeout` decides whether this leg can enter the acceptance tally.
  surface_deadline=$((SECONDS + ${CPUI_SURFACE_TIMEOUT_MS:-45000} / 1000 + 1))
  surface_wait="timeout"
  while [[ ! -f "$SURFACE_READY_FILE" ]]; do
    if ! kill -0 "$APP_PID" 2>/dev/null; then
      fail "hoxay-cpui exited before surface settle; log: $APP_LOG"
    fi
    if (( SECONDS >= surface_deadline )); then
      echo "capture-cpui: warning — surface did not settle within ${CPUI_SURFACE_TIMEOUT_MS:-45000}ms; capturing anyway" >&2
      break
    fi
    sleep 0.25
  done
  [[ -f "$SURFACE_READY_FILE" ]] && surface_wait="settled"
  echo "$surface_wait" >"$SURFACE_WAIT_FILE"
fi

sleep 2
shot "02-${SCENARIO}-settled"

# Stale-surface guard (#1015): `screencapture -l` can return the last
# committed surface instead of the just-presented frame (same flake
# class as the unpainted-canvas warning in capture-shell.sh). When the
# surface settle lands BETWEEN the two shots, identical pixels mean
# the capture path returned a stale frame — retake once and warn if it
# persists. If the ready marker already predates shot 01 the surface
# was settled before the initial capture, so identical shots are the
# expected steady state, not evidence of staleness.
if [[ "${CPUI_WAIT_SURFACE:-}" == "1" ]]; then
  shot1="$OUT/01-${SCENARIO}-initial.png"
  shot2="$OUT/02-${SCENARIO}-settled.png"
  if [[ -f "$shot1" && -f "$shot2" && -f "$SURFACE_READY_FILE" && "$SURFACE_READY_FILE" -nt "$shot1" ]] && cmp -s "$shot1" "$shot2"; then
    echo "capture-cpui: warning — settled shot identical to initial; possible stale surface capture, retaking" >&2
    sleep 1
    shot "02-${SCENARIO}-settled"
    if cmp -s "$shot1" "$OUT/02-${SCENARIO}-settled.png"; then
      echo "capture-cpui: warning — settled shot still identical to initial after retake" >&2
    fi
  fi
fi

# Persist the surface-state record + wait outcome next to the shots —
# the matrix driver folds them into the per-scenario pair manifest
# (fail-closed same-state classification, #1015 2026-12-08 review).
[[ -f "$SURFACE_STATE_FILE" ]] && cp "$SURFACE_STATE_FILE" "$OUT/cpui-surface-state.jsonl"
[[ -f "$SURFACE_WAIT_FILE" ]] && cp "$SURFACE_WAIT_FILE" "$OUT/cpui-surface-wait.txt"

echo "done: $OUT (diagnostics: $DIAG_DIR)"
