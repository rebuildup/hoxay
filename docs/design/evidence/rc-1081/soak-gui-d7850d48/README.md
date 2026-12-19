# 600 s packaged Electron GUI soak @ d7850d48 (macOS)

Long-running stability evidence for the #1081 RC: 10 minutes of continuous
workspace switching against the packaged app, plus process-tree RSS
sampling and teardown reclamation checks. This fills the "No 600 s soak"
gap previously listed in `docs/release-notes.md` → Known limitations.

## Method

- Packaged `release/mac-arm64/hoxay.app` built at `8caf48dc`; verified
  `git diff 8caf48dc..HEAD` touches no product code, so the binary is
  identical to `d7850d48`.
- `quality/terminal-parity/packaged.sh` + `run.ts soak-gui` on isolated
  herdr session `ht3soak` and isolated `XDG_STATE_HOME`.
- Duration 600 000 ms, interval 5 000 ms → 76 completed probe cycles
  (each alternates workspace switches via the real click path, then
  `observe()` + `Performance.getMetrics`).
- External RSS sampler: `ps` over the `hoxay.app/Contents` process tree
  every 30 s (main / GPU / network utility / renderer), 20 samples.

## Result: PASS

- `stability.gui-soak`: **0 failures in 76 probes** over 600 s.
- Renderer `JSHeapUsedSize`: flat at **14 MB** (first = last = max).
- Process-tree RSS: oscillates **126–488 MB** with no monotonic growth —
  mid-soak peaks are workspace-switch transients; the tail samples
  (~126–282 MB) are at or below the early samples. No leak signal over
  the window.
- **Resource reclamation**: after teardown, zero `hoxay.app` processes
  remain; the session `locks/` directory under the herdr socket dir is
  empty (the #1085 session lock file is released/removed on exit).

## Files

- `report.json` — harness report (phase `stability.gui-soak`, pass).
- `history.jsonl` — per-probe history emitted by the harness.
- RSS samples were captured to a scratch file during the run; the
  aggregate trend is recorded above (per-timestamp totals ranged
  477→126 MB with the drop corresponding to idle/GC phases, not exit).

## Limits

- Single OS/backend (macOS packaged Electron). Windows soak and the
  native (GPUI) soak legs remain unmeasured — `run.ts soak-native` and
  `soak-tui` exist but were not run for this candidate.
- 10 minutes is the contract duration, not an endurance test; longer
  soaks remain a post-release option.
