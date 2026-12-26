#!/usr/bin/env bash
# scripts/pen/export.sh — export Pen frames from the canonical
# docs/design/mockups/hoxay-shell.pen to PNG scratch output.
#
# Uses the verified #1309 access path (docs/design/evidence/
# 1309_pen_cli_access.md): the project-local @pen.dev/cli bridged to the
# running pen.dev desktop app via `interactive -a desktop`, because the
# headless editor cannot open .pen schema 2.28 yet. This is a temporary
# schema-compatible route, not a headless one: it shares the user's
# desktop session, so it only issues `execute`/`get_app_state`/`exit`
# calls — never `save()`, document open/select, or any mutation. By
# default the target document must already be open in the app (checked
# via get_app_state); set PEN_EXPORT_OPEN_DOC=1 to allow the bridge to
# open it.
#
# Fail-closed contract (#1312 review):
#   - fresh scratch outputs: a pre-existing <id>.png in outDir is a
#     stale-output failure, not something to hash anyway
#   - every requested id must produce <id>.png; manifest mode must
#     produce every manifest id
#   - manifest-listed frames must match the recorded width/height
#     (exported at scale 1)
#   - the .pen source sha256 must be identical before and after
#   - the interactive run is bounded by PEN_EXPORT_TIMEOUT_S and any
#     missing/extra/failed export exits nonzero
#
# Requires: pen.dev desktop app running, infisical CLI authenticated,
# scripts/pen dependencies installed (`cd scripts/pen && bun install`).
#
#   scripts/pen/export.sh <outDir> [nodeId ...]
#
# With no node ids, exports every frame listed in
# docs/design/evidence/1303/manifest.json (the 18 review frames).
# Env: PEN_EXPORT_TIMEOUT_S (default 600), PEN_EXPORT_OPEN_DOC=1,
#      PEN_EXPORT_CLI (test hook: replace the interactive CLI command).
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
pen_file="$repo_root/docs/design/mockups/hoxay-shell.pen"
manifest="$repo_root/docs/design/evidence/1303/manifest.json"
cli="${PEN_EXPORT_CLI:-$repo_root/scripts/pen/cli}"
TIMEOUT_S="${PEN_EXPORT_TIMEOUT_S:-600}"

if [[ "$#" -lt 1 ]]; then
  printf 'usage: %s <outDir> [nodeId ...]\n' "$0" >&2
  exit 2
fi
out_dir="$1"; shift
mkdir -p "$out_dir"
out_dir="$(cd "$out_dir" && pwd -P)"

fail() { printf 'export: FAIL %s\n' "$*" >&2; exit 1; }

[[ -f "$pen_file" ]] || fail "missing canonical Pen file: $pen_file"
[[ -x "$cli" ]] || fail "missing wrapper: $cli"
command -v python3 >/dev/null || fail "missing python3"

# --- resolve expected ids (+ manifest dims when known) -----------------
# mktemp template needs explicit X's for GNU coreutils (Linux CI);
# macOS mktemp accepts the same form.
tmp="${TMPDIR:-/tmp}"
ids_file="$(mktemp "$tmp/pen-export-ids.XXXXXXXX")"
dims_file="$(mktemp "$tmp/pen-export-dims.XXXXXXXX")"
cmds="$(mktemp "$tmp/pen-export-cmds.XXXXXXXX")"
log="$(mktemp "$tmp/pen-export-log.XXXXXXXX")"
trap 'rm -f "$ids_file" "$dims_file" "$cmds" "$log"' EXIT

sha256_of() {
  if command -v sha256sum >/dev/null; then sha256sum "$1" | awk '{print $1}';
  else shasum -a 256 "$1" | awk '{print $1}'; fi
}

if [[ "$#" -gt 0 ]]; then
  for id in "$@"; do printf '%s\n' "$id" >> "$ids_file"; done
  python3 - "$manifest" > "$dims_file" <<'PY'
import json, os, sys
if os.path.exists(sys.argv[1]):
    m = json.load(open(sys.argv[1], encoding="utf-8"))
    for e in m.get("exports", []):
        print(f'{e["id"]}\t{e["width"]}\t{e["height"]}')
PY
else
  python3 - "$manifest" "$ids_file" "$dims_file" <<'PY'
import json, sys
m = json.load(open(sys.argv[1], encoding="utf-8"))
exports = m.get("exports", [])
with open(sys.argv[2], "w", newline="\n") as f:
    for e in exports:
        f.write(e["id"] + "\n")
with open(sys.argv[3], "w") as f:
    for e in exports:
        f.write(f'{e["id"]}\t{e["width"]}\t{e["height"]}\n')
PY
fi

# bash 3.2 (macOS /bin/bash) has no mapfile — read line-wise instead.
IDS=()
while IFS= read -r line; do IDS+=("$line"); done < "$ids_file"
[[ "${#IDS[@]}" -gt 0 ]] || fail "no node ids to export"

# id charset: Pen ids are alphanumeric; anything else is a quoting hazard
# inside the execute JS string and is rejected rather than escaped blindly.
for id in "${IDS[@]}"; do
  [[ "$id" =~ ^[A-Za-z0-9_-]+$ ]] || fail "unsafe node id: $id"
done

# --- pre-flight: document already open in the desktop app ---------------
uri="file://$pen_file"
export_dir="$out_dir"
if command -v cygpath >/dev/null; then
  uri="file:///$(cygpath -m "$pen_file")"
  export_dir="$(cygpath -m "$out_dir")"
fi
{
  printf 'get_app_state()\n'
  printf 'exit()\n'
} > "$cmds"
if ! "$cli" interactive -a desktop < "$cmds" > "$log" 2>&1; then
  fail "pre-flight get_app_state failed; is the pen.dev desktop app running?"
fi
grep -qF "$uri" "$log" || {
  if [[ "${PEN_EXPORT_OPEN_DOC:-0}" != "1" ]]; then
    fail "document not open in pen.dev app: $pen_file (set PEN_EXPORT_OPEN_DOC=1 to let the bridge open it)"
  fi
}

# --- fresh-output guard --------------------------------------------------
stale=0
for id in "${IDS[@]}"; do
  if [[ -e "$out_dir/$id.png" ]]; then
    printf 'export: FAIL stale output exists: %s/%s.png (use a fresh scratch dir)\n' "$out_dir" "$id" >&2
    stale=1
  fi
done
[[ "$stale" -eq 0 ]] || exit 1

# --- source hash before --------------------------------------------------
before="$(sha256_of "$pen_file")"

# --- build export commands (scale 1 = manifest pixel size) ---------------
: > "$cmds"
for id in "${IDS[@]}"; do
  printf 'execute({ uri: "%s", input: "Export([\\"%s\\"], \\"png\\", \\"%s\\", {scale: 1})" })\n' \
    "$uri" "$id" "$export_dir" >> "$cmds"
done
printf 'exit()\n' >> "$cmds"

# --- bounded run ----------------------------------------------------------
"$cli" interactive -a desktop < "$cmds" > "$log" 2>&1 &
cli_pid=$!
deadline=$(( $(date +%s) + TIMEOUT_S ))
while kill -0 "$cli_pid" 2>/dev/null; do
  if [[ "$(date +%s)" -ge "$deadline" ]]; then
    kill "$cli_pid" 2>/dev/null || printf 'warn: could not stop export pid %s\n' "$cli_pid" >&2
    wait "$cli_pid" 2>/dev/null || printf 'warn: export pid %s wait returned nonzero\n' "$cli_pid" >&2
    fail "export run exceeded ${TIMEOUT_S}s"
  fi
  sleep 1
done
wait "$cli_pid" || fail "interactive export exited nonzero (see log)"

# --- export-count + error scan -------------------------------------------
exported="$(awk '/Exported /{n++} END{print n+0}' "$log")"
[[ "$exported" -eq "${#IDS[@]}" ]] || \
  fail "expected ${#IDS[@]} exports, interactive reported $exported (missing/failed export)"
if grep -q 'Fatal error\|"isError":true\|ERROR' "$log"; then
  fail "interactive log contains an error"
fi

# --- per-file validation --------------------------------------------------
python3 - "$out_dir" "$ids_file" "$dims_file" <<'PY'
import hashlib, os, struct, sys

out_dir, ids_file, dims_file = sys.argv[1], sys.argv[2], sys.argv[3]
ids = [l.strip() for l in open(ids_file) if l.strip()]
dims = {}
for line in open(dims_file):
    parts = line.rstrip("\n").split("\t")
    if len(parts) == 3:
        dims[parts[0]] = (int(parts[1]), int(parts[2]))

failures = []
for node_id in ids:
    path = os.path.join(out_dir, node_id + ".png")
    if not os.path.isfile(path):
        failures.append(f"{node_id}: missing {path}")
        continue
    data = open(path, "rb").read()
    if len(data) < 24 or data[:8] != b"\x89PNG\r\n\x1a\n":
        failures.append(f"{node_id}: not a PNG")
        continue
    w, h = struct.unpack(">II", data[16:24])
    expect = dims.get(node_id)
    if expect and (w, h) != expect:
        failures.append(f"{node_id}: dims {w}x{h} != manifest {expect[0]}x{expect[1]}")
        continue
    digest = hashlib.sha256(data).hexdigest()
    dim = f"{w}x{h}" if expect else "unverified-dims"
    print(f"{digest}  {path}  {dim}")

if failures:
    for f in failures:
        print(f"export: FAIL {f}", file=sys.stderr)
    sys.exit(1)
PY

# --- source hash after (must be unchanged) --------------------------------
after="$(sha256_of "$pen_file")"
[[ "$after" == "$before" ]] || fail "source .pen mutated during export ($before -> $after)"

printf 'export: PASS %d frame(s) from %s\n' "${#IDS[@]}" "$pen_file"
