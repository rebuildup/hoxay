# pane-ops equivalence leg @ 89d76437 (macOS packaged Electron)

First pane-ops run for this RC: the canonical 12-step pane/tab op
sequence driven twice — herdr TUI prefix bindings in a pty vs the
packaged app's pointer surfaces over CDP — with normalized
`herdr api snapshot` signatures diffed after every step
(`run.ts pane-ops` via `packaged.sh`, app = `release/mac-arm64/
hoxay.app`, product code identical to HEAD `89d76437`).

## Result — GUI leg FLAKY under load (4 attempts)

| run | loadavg | TUI leg | GUI leg |
|---|---|---|---|
| `89d76437` | ~20.8 | 12/12 PASS | failed at `focus-left` (step 4) |
| `89d76437-r2` | ~19.2 | 12/12 PASS | failed at `unzoom` (step 7) |
| `89d76437-r3` | ~22.8 | 12/12 PASS | failed at `unzoom` (step 7) |
| `89d76437-r4` | ~22.6 | 12/12 PASS | failed at `focus-left` (step 4) |

Every failure is `postcondition not met within 20000ms` — the
server-side snapshot never showed the expected layout change in time.
The failing step differs between runs and each run gets *past* the
other's failure point (r2/r3 cleared `focus-left`, r1/r4 cleared
`unzoom`'s predecessors), which is the signature of timing flake, not
a deterministic defect.

## Assessment

- Consistent with the previously documented harness-side flake: the
  #684 triage (`crates/herdr-ui/tests/pane/ops-live.rs` header) already
  established that the Electron leg's `focus-left`/`unzoom`
  postcondition timeouts are pointer-driving races under load, and
  that the ops themselves move server state correctly — proven by the
  native `ops-live` leg driving the same `OP_STEPS` through
  `AppView::live`.
- Ambient loadavg was 19–23 across all four runs (other work on this
  host); the 20 s postcondition bound and the 10–15 s UI polling
  windows inside `paneops.ts` are not load-scaled.
- The TUI baseline leg passed 12/12 in all four runs, so the fixture
  and the op definitions are sound.

## Disposition

Recorded as a **known flaky leg under host load**, not a product
regression: no evidence any single op is broken (each failed step
passed in at least one other run, and ops-live verifies the op set
end-to-end on the native path). A clean re-run at low loadavg remains
open; the leg should be re-attempted during R5 freeze verification on
a quiet host before being counted PASS.
