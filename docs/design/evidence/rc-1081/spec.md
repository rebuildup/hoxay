# RC evidence — program #1081 (release integration)

- Candidate SHA: `e48190dc` (`release-0-9-0`)
- Recorded: 2026-12-07, macOS arm64, 10 CPUs
- Isolation: every leg used an isolated herdr session
  (`ht3rc1081*` / `ht3probe` / `ht3poll` / `ht3gpui`), the machine-global
  lease + watchdog + reap-only-what-we-spawned harness
  (`quality/tui-parity/*.sh`), and an isolated `XDG_STATE_HOME`. The
  maintainer's live session was never a target.
- This directory is the R1/R4/R5 evidence set for the next train after
  v0.9.0. The acceptance contract it is measured against is
  `docs/release-spec.md`.
- Raw PNG captures stay local (repo policy: only optimized WebP +
  manifest are committed). The PNGs can be regenerated with
  `scripts/capture-cpui.sh` (CPUI) and the CDP capture used for the
  packaged Electron leg.

## Artifacts

| File | What it shows |
| --- | --- |
| `01_electron_operable.webp` | packaged Electron product, captured **after** the product's own operability probe (`window.__herdrT3Ui.observe()` answering with a route) succeeded |
| `02_cpui_window.webp` | real CPUI product window (`hoxay-cpui`, debug build of the same SHA), same 1440×900 shell |
| `manifest.json` | machine-readable index: capture hashes, the startup measurements, the corpus verdicts, and the explicit not-verified list |
| `03_electron_gui_report.json` | `quality/tui-parity/run.ts gui` report for the packaged Electron app — **FAIL** |
| `04_native_workflow_report.json` | `quality/tui-parity/run.ts workflow --side native` report for the GPUI product path — **PASS 6/6** |

## Startup: Electron vs native, same SHA, same host, same method

Both numbers are spawn-anchored: the clock starts at the app's own spawn
timestamp, and "operable" is the product's own signal
(`observe()` answers with a route **and** the health path responds), the
same signal `quality/tui-parity/run.ts` uses for `startup.operable`.

| Path | CDP/boot | first frame | operable | verdict vs 5s contract |
| --- | --- | --- | --- | --- |
| **Electron (packaged)** | 13,894 ms | — | **17,334 ms** | **FAIL** (3.5× over) |
| **GPUI native** | 318 ms (`window_open`) | 1,041 ms | **1,863 ms** (`bridge_ready`) | **PASS** |

Electron phase detail (spawn-anchored, from the continuous probe):

```
 13,894 ms  CDP endpoint reachable
 14,103 ms  observe-unavailable
 14,306 ms  observe-unavailable
 14,513 ms  observe-unavailable
 17,334 ms  observe-ok (route "#/w//") + health ok (917 ms)
```

GPUI phase detail (from the product's own `startup.*` marks):

```
     0 ms  app_init
   318 ms  window_open
   806 ms  bridge_hostStart
   816 ms  bridge_hubStartDone
 1,039 ms  view_construct
 1,041 ms  view_firstFrame
 1,863 ms  bridge_ready
```

**The Electron failure is not load.** A re-run at loadavg 20 (down from
50) still failed `startup.operable` (`sidebar.readyMs = 7078`, still over
the 5,000 ms contract), and the phase breakdown shows the time is spent
**before** the product's own code can answer — Chromium process spawn, not
a product-side cost. This is consistent with
`docs/design/migration-policy.md` §8, but §8's "the native shell removes
the spawn floor" conclusion does **not** apply to Windows 11, whose only
shipping path is Electron. See issue #1083.

## Behavioural corpus: native passes, Electron fails startup

`quality/tui-parity/run.ts workflow --side native` at `e48190dc`,
loadavg 26:

```
[workflow] terminal.editor.roundtrip      PASS  8129ms
[workflow] terminal.scrollback.read        PASS 12963ms
[workflow] agents.visibility               PASS  2648ms
[workflow] agents.blocked.prompt           PASS  8125ms
[workflow] workspace.switch.continuity     PASS  5687ms
[workflow] client.restart.continuity       PASS  1561ms
PASS workflow.native
```

The packaged Electron `gui` leg at the same SHA failed
`startup.operable` (and, in the first run, `workspace.switch` and
`terminal.scroll` as downstream effects of the same 5 s window).

## CPUI window is a real product window, but not yet equivalent

`02_cpui_window.png` shows the real `hoxay-cpui` window with live herdr
data: the sidebar lists the two fixture workspaces (`ui-a`, `ui-b`) with
their tab/pane counts and machine, the tab strip shows the focused tab,
and the terminal canvas renders real scrollback (lines 362–400) with a
visible cursor. It is not a story fixture.

Differences against the Electron reference are recorded in the R4 visual
review (issue #1081 comment) and include the terminal background image
present in Electron and absent in CPUI. The CPUI window also renders at
2× device pixels (2880×1800) — same logical 1440×900 shell.

## Sustained use: 600 s on both macOS backends

| Path | Duration | Probes | Verdict |
| --- | --- | --- | --- |
| Electron (packaged, macOS) | 600 s @ 5 s | 85/85 | **PASS** |
| GPUI native (macOS) | 600 s @ 5 s | 82/82 | **PASS** |

The Electron leg drives the app over CDP; each probe clicks a
workspace row and requires the observation path to answer within a 10 s
liveness bound. The renderer heap stayed flat at 17 MB across the whole
run, so there is no leak. Issue #649's hang does not reproduce at this
SHA.

The native leg is **new** — there was no native soak driver before this
work, so this is the first long-run measurement of the shipping macOS
path. It drives the GPUI host over the same conformance transport the
workflow leg uses, alternating a workspace switch (the routine operation
#649 observed stalling) and then requiring the client to still answer.
82/82 probes passed with no failure.

## Independent visual review (R4)

An independent reviewer read the actual rendered images — the packaged
Electron product and the real `hoxay-cpui` window — against the
canonical Electron/T3 reference, and reported defects in structure,
icons, typography, colour/surface, terminal surface and operability.

**Verdict: not visually equivalent.** Eight defects, in priority order:

1. The **terminal canvas background image is absent** in CPUI. Electron
   renders the user's starfield across the canvas; the CPUI canvas is
   flat `#000000`, and the artwork only leaks into the header band as
   grain. This is a functional difference, not a decorative one.
2. The **header band carries grain and 1 px vertical seams** every
   256 logical px in CPUI, where the reference is flat `#000000`; and
   the CPUI canvas starts at **60 logical px instead of the contracted
   52** — 8 px off the app-shell layout contract.
3. The **header breadcrumb type is ~20 % smaller** (`ui-a` cap height
   7.5 vs 10 logical px; the `/` separator 9.5 vs 12.5).
4. The **agent `?` badge is clipped by a hard edge** with a rectangular
   block behind it, in both sidebar rows and the tab pill; the robot
   glyph is 15.5 vs 18.5 logical px.
5. The **tab pill is an outlined rect** 10 logical px wider, not the
   reference's filled chip.
6. **Icons and labels are ~35 % brighter** (`rgb(163,163,163)` vs
   `rgb(121,121,121)`); the selected-row fill is darker.
7. **Sidebar row spacing is looser** and the gear is misaligned from
   its own magnifier.
8. The **`w2:p1` label is shifted 20 logical px left**; the right
   cluster gaps are wider.

### Provenance of the CPUI capture — checked, not assumed

The reviewer observed that ~19 % of the CPUI PNG is byte-identical to
the Electron PNG and questioned whether the CPUI evidence was an
independent render. That was verified by pixel comparison:

```
byte-identical pixels: 1006731 / 5184000 = 19.42%
  sidebar interior: 98.67%
  canvas:            0.00%
  header band:       0.01%
```

The identical region is the **sidebar grain only**. Both backends draw
the *same canonical asset* — `--surface-grain`, a 256 px fractal-noise
tile (the SVG `feTurbulence` in `src/index.css:629` and
`assets/cpui/surface-grain.png` included by
`crates/ui-cpui/src/grain.rs`). The canvas is 0 % identical, so these
are two independent renders sharing one canonical texture: a
faithful-port artifact, **not** a derived or doctored image. The
reviewer's concern is refuted; the capture is valid independent product
evidence.

The eight defects are tracked in issue #1088.

## What is NOT in this evidence set

Stated explicitly so nothing here reads as a pass that was not run.
This is the point-in-time record for the `e48190dc` session; for the
current unverified list see `manifest.json` → `not_verified`, which has
been refreshed with later evidence (Windows legs, 600 s soaks):

- **Windows 11** — no leg was run on Windows in this session. The
  `device-windows` host was reachable but no Windows leg was executed.
- **Packaged-Electron on Windows** — unmeasured.
- **600 s soak** — not run in this session (the TUI leg only).
- **GPUI 600 s soak** — no native soak driver exists.
- **Remote / SSH machine leg** — not run.
- **Managed install → update → rollback** — not run; the distribution
  defects in issue #1085 are unresolved.
- **IME on a real OS input method** — not run.
- **CPUI plugin surfaces** — 14 of 16 surface kinds are placeholders in
  the product (issue #1084); only `machines` and `sessions` carry live
  plugin data.
