# #1309 Pen CLI access evidence

Date: 2026-12-12. Scope: prove the Pen CLI path required by #1309 —
authentication, read of `docs/design/mockups/hoxay-shell.pen`, export of a
specified node to scratch, and non-mutation of the canonical `.pen`.

## Setup

- CLI: `@pen.dev/cli` 0.3.23, project-local at `scripts/pen/`
  (`package.json` + `bun.lock`; `node_modules/` is git-ignored).
- Auth: `PEN_CLI_KEY` fetched at run time from the shared FlashBeat
  Infisical project (`workspaceId 0645e78f-ae7a-48b3-8597-4986be983496`,
  env `dev`, domain `https://secrets.rebuildup.dev`) by
  `scripts/pen/cli`. Only `PEN_CLI_KEY` is injected into the pen
  process; no other FlashBeat secret is exposed, and the value is never
  printed, logged, or passed as a CLI argument.
- hoxay has no Infisical project binding; FlashBeat's `.infisical.json`
  is not reused or replaced.

## Results

| Check | Result |
| --- | --- |
| `pen status` | Active — CLI Key auth (account details intentionally not recorded) |
| Headless `pen --in hoxay-shell.pen --export …` | FAIL — editor rejects `.pen` schema `2.28` (CLI 0.3.23 supports `2.26`) |
| `pen interactive -a desktop` + `execute({ uri, input })` | PASS — read `Pages()` on the canonical file |
| `Export(["pmcz9"], "png", …)` via same path | PASS — wrote `/tmp/pen-1309/export/pmcz9.png` (76,448 bytes) |
| `.pen` mutation | NONE — `shasum -a 256` identical before and after: `03c25f97dd31977c56affea87f90be281f714b398ecc125c89c56fd971f8ecbd` |

## Working invocation

```sh
cd scripts/pen && bun install   # once
cd ../..
scripts/pen/cli status
scripts/pen/cli interactive -a desktop <<'EOF'
execute({ uri: "file:///abs/path/hoxay-shell.pen",
          input: "for (const p of Pages()) Print(p.id, p.name)" })
execute({ uri: "file:///abs/path/hoxay-shell.pen",
          input: "Export([\"pmcz9\"], \"png\", \"/tmp/pen-1309/export\")" })
exit()
EOF
```

`pen interactive -a desktop` requires the pen.dev desktop app to be running
with the document loadable (schema 2.28). Headless `--in/--export` cannot
open 2.28 files until `@pen.dev/cli` ships an editor that supports them;
until then the desktop-bridge interactive path is the supported read/export
route. The `pencil` MCP `execute` tool accepts the same `file://` URI and is
equivalent for read-only inspection.

## Automation

`scripts/pen/export.sh <outDir> [nodeId …]` is the fail-closed wrapper:
no ids exports all 18 `docs/design/evidence/1303/manifest.json` frames,
ids export named nodes, each output is exported at `scale: 1` and
validated against the manifest pixel size, every requested id must
produce a fresh `<id>.png` (pre-existing files are rejected as stale),
the `.pen` sha256 must be identical before and after, the interactive
run is time-bounded, and any deviation exits nonzero. Covered by
`scripts/pen/export.test.ts` (stubbed CLI: missing/partial/stale/
wrong-dims/unsafe-id/unopened-doc/source-mutation cases). The bridge
only issues `execute`/`get_app_state`/`exit` — never `save()` or
document open/select; by default the target document must already be
open in the user's pen.dev app (`PEN_EXPORT_OPEN_DOC=1` overrides).
Verified 2026-12-12: `rQn7x` + `oEOh5` exported at 1440×924; `.pen`
hash unchanged.

## Non-mutation proof

```
before: 03c25f97dd31977c56affea87f90be281f714b398ecc125c89c56fd971f8ecbd docs/design/mockups/hoxay-shell.pen
after:  03c25f97dd31977c56affea87f90be281f714b398ecc125c89c56fd971f8ecbd docs/design/mockups/hoxay-shell.pen
```

`git status`/`git diff` on `docs/design/mockups/` stayed clean.
