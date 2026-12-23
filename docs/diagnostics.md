# Diagnostics and performance metrics

The bridge records in-process performance counters for the herdr RPC
path, the bridge session loop, machine polling, and the plugin data
plane (issue #416 / #425). The surface exists so snapshot/RPC/plugin
load can be compared before and after structural changes without
attaching a profiler.

## Surface

- Dev server: `GET /api/metrics` (same host/origin guard as `/api/*`)
- Desktop app: `window.herdrT3.metrics()` over IPC
- Client helper: `fetchMetrics()` in `web/src/lib/client/api.ts`

Counters are process-local; they reset on restart. Shapes are owned by
`web/server/bridge/metrics.ts`.

## Metric names

| Name | Kind | Labels | Meaning |
| --- | --- | --- | --- |
| `herdr.rpc` | timer | `method` | one herdr RPC call, connect through reply |
| `bridge.snapshot.schedule` | counter | `cause` (`event` / `subscription_error` / `subscription_close` / `rpc` / `queued`) | snapshot refetch triggers |
| `bridge.snapshot.push` | counter | — | snapshots pushed to clients |
| `bridge.snapshot.push.unchanged` | counter | — | refetches whose content matched the last push (deduped, issue #423) |
| `bridge.snapshot.push.error` | counter | — | failed snapshot fetches |
| `bridge.subscription.open/close/reopen` | counter | — | events.subscribe lifecycle |
| `machine.refresh` | timer | — | one full machine state refresh |
| `machine.probe` | timer | `ok` | machine liveness probe |
| `client.frame` | counter | `type` | server→client frames emitted |
| `plugin.discovery.hit/miss` | counter | — | plugin_list discovery cache |
| `plugin.capability.hit/miss` | counter | — | plugin capability document cache |
| `plugin.exec` | timer | `what` (`plugin_list` / `plugin_call` / `capability`), `ok` | one plugin CLI spawn |

Timers report `count`, `totalMs`, `avgMs`, `maxMs`, `lastMs` per label
set. `metricTimed` adds `ok=true|false` automatically.

## Baseline (release-0-6.0, issue #416)

Measured on the running app before the #422 fix: ~125 unique
`bun run src/cli.ts` PIDs over ~40s (~3 spawns/s sustained) during
herdr event flow. Re-measurement procedure: start the app against an
isolated herdr session, drive a representative workload, then diff
`plugin.exec{what=plugin_call}` / `plugin.discovery.miss` counters and
`machine.probe` timings.

## Native (GPUI) stall forensics — issue #715

The Electron renderer probe `web/src/lib/client/diagProbe.ts` (issue #649) has a
native port in `crates/herdr-ui/src/debug/forensics.rs`, always on and
bounded. It keeps the same evidence classes so a stall on the GPUI
path leaves a record:

- a ring of probe events (`MAX_EVENTS` = 2048) — navigations and
  stall-grade events only; per-frame traffic is counters, never ring
  entries,
- a pending-RPC ledger (`rpc`, `plugin_call`/`plugin_list`,
  `machine_add`/`update`/`remove`, and link-side `pane.scroll`) with
  send time/kind/peer, settled by `rpc_result` or swept as `rpc_stale`
  after 30 s,
- a pending-frame ledger for `subscribe_terminal`, resolved by the
  first `terminal_data`, `terminal_closed`, unsubscribe or detach,
  swept as `attach_stale` after 15 s,
- a 250 ms heartbeat measuring UI-thread lag (tick gap − interval),
  the `setInterval` analogue,
- a frame-due probe: bridge/poll-driven repaints that should render
  but do not surface as `frame_stall` after 500 ms,
- AttachEgress queue depth sampled per heartbeat
  (`egress_queue_high` past 512 ops).

Stall-grade events append a full dump — pending ledgers, last-seen
timestamps, frame counts, lag peak, trailing ring events — as one JSON
line to `<config>/logs/diag.jsonl` (the
`<userData>/logs/herdr-t3.log` analogue; `HERDR_T3_CONFIG_DIR`
redirects it, fixtures without `persist_dir` write nowhere). Dumps are
throttled to one per 5 s; the in-memory `dump_json` is always current.

Reachability: `AppView::forensics_diagnostics_json()` returns the same
JSON shape (the `window.__herdrT3Diag.dump()` analogue) next to
`memory_diagnostics_json()`; `AppView::forensics()` exposes the shared
`Arc<Mutex<Forensics>>` handle for tests/harnesses. The full
field-by-field semantics mapping vs `diagProbe.ts` lives in the
`forensics.rs` module doc.
