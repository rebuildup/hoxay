#!/usr/bin/env bash
# scripts/pen/export.sh — export Pen frames from the canonical
# docs/design/mockups/hoxay-shell.pen to PNG scratch output.
#
# Uses the verified #1309 access path (docs/design/evidence/
# 1309_pen_cli_access.md): the project-local @pen.dev/cli bridged to the
# running pen.dev desktop app via `interactive -a desktop`, because the
# headless editor cannot open .pen schema 2.28 yet. Only read/export
# operations are issued; save() is never called and the source file is
# not modified (callers may re-hash it to prove non-mutation).
#
# Requires: pen.dev desktop app running, infisical CLI authenticated,
# scripts/pen dependencies installed (`cd scripts/pen && bun install`).
#
#   scripts/pen/export.sh <outDir> [nodeId ...]
#
# With no node ids, exports every frame listed in
# docs/design/evidence/1303/manifest.json (the 18 review frames).
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
pen_file="$repo_root/docs/design/mockups/hoxay-shell.pen"
manifest="$repo_root/docs/design/evidence/1303/manifest.json"
cli="$repo_root/scripts/pen/cli"

if [[ "$#" -lt 1 ]]; then
  printf 'usage: %s <outDir> [nodeId ...]\n' "$0" >&2
  exit 2
fi
out_dir="$1"; shift || true
mkdir -p "$out_dir"

if [[ ! -f "$pen_file" ]]; then
  printf 'missing canonical Pen file: %s\n' "$pen_file" >&2
  exit 1
fi
if [[ ! -x "$cli" ]]; then
  printf 'missing wrapper: %s\n' "$cli" >&2
  exit 1
fi

uri="file://$pen_file"
cmds="$(mktemp -t pen-export-cmds)"
trap 'rm -f "$cmds"' EXIT

if [[ "$#" -gt 0 ]]; then
  for id in "$@"; do
    printf 'execute({ uri: "%s", input: "Export([\\"%s\\"], \\"png\\", \\"%s\\")" })\n' \
      "$uri" "$id" "$out_dir" >> "$cmds"
  done
else
  python3 - "$manifest" "$uri" "$out_dir" > "$cmds" <<'PY'
import json, sys
manifest, uri, out_dir = sys.argv[1], sys.argv[2], sys.argv[3]
exports = json.load(open(manifest))["exports"]
for e in exports:
    print('execute({ uri: "%s", input: "Export([\\"%s\\"], \\"png\\", \\"%s\\")" })'
          % (uri, e["id"], out_dir))
PY
fi
printf 'exit()\n' >> "$cmds"

"$cli" interactive -a desktop < "$cmds"

printf '\nexports in %s:\n' "$out_dir"
for f in "$out_dir"/*.png; do
  [[ -e "$f" ]] || continue
  shasum -a 256 "$f"
done
