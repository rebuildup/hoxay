# R5 freeze verification — candidate `7c677fcf` (`release-0-9-0` HEAD)

Frozen candidate: **`7c677fcff825234e47c074bf15ca9672f6013d5f`** — the
merge of #1113 (`chore(#1112): bump version to 0.10.0`). The tree is
byte-identical to `ee204d25` (the version-bump commit), which is what the
macOS legs measured (`r5-ee204d25/`); the Windows legs measured the merge
SHA directly (`r5-7c677fcf/`). Version: **0.10.0** (minor bump per
`docs/release-spec.md` §1).

All legs ran against real packaged artifacts built at the freeze tree:
`release/mac-arm64/hoxay.app` (Electron, `CFBundleShortVersionString`
0.10.0), `native-dist/hoxay.app` (GPUI release build, 0.10.0), and
`release/win-unpacked/hoxay.exe` + `hoxay Setup 0.10.0.exe` on
device-windows. Isolated herdr sessions only (`ht3r5f*`, `ht3r5win`,
`ht3r5boot`, `ht3r5nat`); the maintainer's live session was never a target.

## macOS arm64 — Electron (packaged)

| leg | result | key numbers |
| --- | --- | --- |
| `run.ts gui` (`gui/`) | **PASS** | startup.operable 4984 ms (contract 5000), switch 896/478 ms, scroll 39 ms, input 53 ms — run under `--in-process-gpu --disable-gpu-compositing` (see host note) |
| `run.ts gui` (`gui-fast/`) | **PASS** | startup.operable **1910 ms**, switch 65/67 ms, scroll 153 ms, input 33 ms — under `--in-process-gpu --disable-gpu-vsync --disable-frame-rate-limit` |
| `run.ts workflow --side gui` (`workflow-gui/`) | **PASS 6/6** | editor.roundtrip 4003, scrollback.read **4363**, agents.visibility 1500, agents.blocked.prompt 4832, switch.continuity 3132, restart.continuity 705 ms |
| `run.ts soak-gui` 600 s (`soak-gui/`) | **PASS** | 64 probes @5 s, renderer heap flat 13 MB first→last→max |
| `./scripts/ci.sh` | **PASS** | typecheck + `bun test` + differential harness + icon-ledger + layer-gates |

Earlier same-tree attempt (`r5-730f496a/`, product code identical —
`730f496a..ee204d25` is the version string only): gui PASS (4984 ms),
workflow.gui PASS 6/6 (scrollback.read 29062 ms — 97 % of the 30 s
deadline).

## macOS arm64 — GPUI native (packaged, release build)

`native-dist/hoxay.app` rebuilt via `bun run native:pack --release` at the
freeze tree; launched against isolated session `ht3r5nat` with isolated
`XDG_STATE_HOME`, product's own `startup.*` stderr marks:

| mark | ms |
| --- | --- |
| app_init | 0 |
| window_open | 250 |
| view_construct | 380 |
| bridge_ready | **942** |

PASS — far under the 5000 ms contract (debug-profile measurement at
`238def27` was 1933 ms; release is faster still).

## Windows 11 — Electron (packaged `win-unpacked`)

Driven over CDP on device-windows, isolated session `ht3r5win`, isolated
`XDG_STATE_HOME` (`r5-7c677fcf/`):

| leg | result | key numbers |
| --- | --- | --- |
| `run.ts gui` | **PASS** | switch 55/34 ms, scroll 34 ms, input-delivery 84 ms; startup not measured by this leg (no `HERDR_T3_APP_SPAWN_MS`) — see bootprobe |
| `run.ts workflow --side gui` | **5/6** | editor.roundtrip 4368, scrollback.read 6353, agents.visibility 1547, switch.continuity 3103, restart.continuity 1620 ms all PASS; **`agents.blocked.prompt` FAIL — "no agent is waiting for an answer" (all three fixture agents idle)** |
| `scripts/evidence/bootprobe.ts` (`bootprobe.jsonl`) | **PASS** | `operableAt=1539 ms` spawn-anchored vs the 5000 ms contract |

`agents.blocked.prompt` is the documented real-agent timing nondeterminism
(#1089 evidence: fails/passes across runs depending on whether a fixture
agent happens to be awaiting an answer). It passed on macOS at the same
SHA and on Windows at `64265b97`; the failure mode is agent-side timing,
not a product defect — recorded as FAIL, not waived.

## Host note — why two Electron flag sets appear

This Mac's GPU process is unstable after ~5 days uptime: the stock binary
crashes its GPU process (exit 15) and falls back to a vsync-throttled
compositor (~5 fps measured via rAF gaps of ~210 ms). Under that fallback
the workflow leg's frame-bound scrollback.read exceeded its 30 s deadline
twice (product code identical to runs that pass). Adding
`--disable-gpu-vsync --disable-frame-rate-limit` restored unthrottled
frames (rAF ~1 ms) and every leg passed with large margins; manual CDP
scroll probing confirmed product scroll behaviour is correct under both
flag sets. The shipped binary is unmodified — these are measurement-host
flags only.

## Not verified at the freeze SHA (unchanged external/manual items)

- managed install → update → rollback — pc-setup #394/#443 open
- real OS IME composition — manual leg
- Windows `tui`/`workflow --side tui`/`--side native` — POSIX-only harness
- Windows IME/clipboard (clipboard: OSC 52/BEL confirmed undelivered on
  all surfaces, hoxay#1101 / herdrdev/herdr#6381 — declared limitation)
- CPUI packaged leg — opt-in candidate only; placeholders declared (#1084)
