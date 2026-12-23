#!/usr/bin/env bun
/**
 * Fast, deterministic resource-contract check for the performance gate
 * (issue #552, program #416/#425).
 *
 * The RC evaluation leg (perf-memory-bench / perf-frame-bench +
 * perf-observe compare) is too heavy for per-commit CI, so the ticket
 * gate verifies the *contract* instead: every bounded resource the
 * benches rely on must still exist in source, must still be exercised
 * by unit tests, and — where it can be verified without a DOM or a
 * spawned process — must still behave correctly right now.
 *
 * A removed or gutted contract piece FAILS this check loudly; it is not
 * a benchmark and never measures wall-clock performance.
 *
 * Usage: bun scripts/check/perf-contract.ts [--self-test]
 */
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { LruCache } from "../../web/src/lib/memory/lru.ts";
import {
  evaluateMemoryBudget,
  memoryBudgetStatus,
  registerMemoryProbe,
  registerMemoryShedder,
} from "../../web/src/lib/memory/budget.ts";
import { metricAdd, metricsReset, metricsSnapshot } from "../../web/server/bridge/metrics.ts";
import { sampleGpuiReport, validateGpuiReport } from "../schema/perf-gpui.ts";

const REPO_ROOT = join(import.meta.dir, "../..");
const read = (rel: string): string => readFileSync(join(REPO_ROOT, rel), "utf8");

/** Pure matcher — separated so --self-test can prove it rejects. */
function matchPatterns(src: string, patterns: RegExp[], label: string): string[] {
  return patterns
    .filter((p) => !p.test(src))
    .map((p) => `${label}: no longer matches ${p}`);
}

interface ContractPiece {
  id: string;
  description: string;
  /** Return a list of failure reasons; empty = pass. */
  verify: () => string[];
}

/** Source must contain every pattern; test files must contain theirs. */
function sourceHas(rel: string, patterns: RegExp[], label = rel): string[] {
  if (!existsSync(join(REPO_ROOT, rel))) return [`${label}: ${rel} missing`];
  return matchPatterns(read(rel), patterns, label);
}

function fileHas(rel: string, patterns: RegExp[]): string[] {
  if (!existsSync(join(REPO_ROOT, rel))) return [`test coverage missing: ${rel} not found`];
  return matchPatterns(read(rel), patterns, `test coverage ${rel}`);
}

const PIECES: ContractPiece[] = [
  {
    id: "scrollback-byte-cap",
    description: "per-pane scrollback byte cap (SCROLLBACK_MAX_BYTES / scrollback_bytes) on both engines",
    verify: () => [
      ...sourceHas("web/shared/ghostty/engine.ts", [
        /SCROLLBACK_MAX_BYTES_DEFAULT\s*=/,
        /scrollbackBytes/,
        /SCROLLBACK_MAX_BYTES/,
      ]),
      ...sourceHas("web/src/lib/ghostty/session.ts", [/scrollbackBytes\s*=\s*SCROLLBACK_BYTES/]),
      ...sourceHas("crates/terminal-core/src/engine.rs", [/scrollback_bytes/]),
      ...fileHas("web/shared/ghostty/engine.test.ts", [/scrollback/i]),
      ...fileHas("crates/terminal-core/tests.rs", [/scrollback/i]),
    ],
  },
  {
    id: "memory-budget-shed",
    description: "aggregate memory budget with lossless cache shedding (web/src/lib/memory/budget.ts)",
    verify: () => {
      const failures = sourceHas("web/src/lib/memory/budget.ts", [
        /registerMemoryProbe/,
        /registerMemoryShedder/,
        /shedMemoryCaches/,
        /evaluateMemoryBudget/,
        /BUDGET_BYTES/,
      ]);
      // Functional proof: an over-budget probe must trigger every
      // registered shedder through evaluateMemoryBudget.
      try {
        let shedRuns = 0;
        const offShed = registerMemoryShedder("contract-check", () => {
          shedRuns++;
        });
        const budget = memoryBudgetStatus().budgetBytes;
        const offProbe = registerMemoryProbe("contract-check", () => budget + 1);
        // The probe stays over budget after shedding, so the watchdog
        // attribution warning fires — expected here; keep CI output clean.
        const origWarn = console.warn;
        console.warn = () => {};
        let status: ReturnType<typeof evaluateMemoryBudget>;
        try {
          status = evaluateMemoryBudget(Date.now());
        } finally {
          console.warn = origWarn;
        }
        offProbe();
        offShed();
        if (!status.overBudget) failures.push("memoryBudget: over-budget probe not reported");
        if (shedRuns === 0) failures.push("memoryBudget: shedder never ran under budget pressure");
      } catch (error) {
        failures.push(`memoryBudget functional check threw: ${error}`);
      }
      return failures;
    },
  },
  {
    id: "bridge-slot-queue-cap",
    description: "bridge attach slot queue caps (SLOT_QUEUE_MAX_OPS / SLOT_QUEUE_MAX_BYTES)",
    verify: () => [
      ...sourceHas("web/server/bridge/core.ts", [
        /SLOT_QUEUE_MAX_OPS\s*=/,
        /SLOT_QUEUE_MAX_BYTES\s*=/,
        /slot\.queueBytes \+ bytes > SLOT_QUEUE_MAX_BYTES/,
      ]),
      ...fileHas("web/server/bridge/core.test.ts", [/queue cap/i]),
    ],
  },
  {
    id: "pane-pending-cap",
    description: "PaneTerminal pending-frame caps before the surface exists (PENDING_MAX_BYTES / PENDING_MAX_FRAMES)",
    verify: () =>
      sourceHas("web/src/components/pane/terminal.tsx", [
        /PENDING_MAX_BYTES\s*=/,
        /PENDING_MAX_FRAMES\s*=/,
        /streamOverflow/,
      ]),
  },
  {
    id: "plugin-exec-semaphore",
    description: "bounded concurrent plugin execs (DEFAULT_MAX_CONCURRENT_EXECS / maxConcurrentExecs)",
    verify: () => [
      ...sourceHas("web/server/plugins/host.ts", [
        /DEFAULT_MAX_CONCURRENT_EXECS\s*=/,
        /maxConcurrentExecs/,
      ]),
      ...fileHas("web/server/plugins/host.test.ts", [/concurrent execs per machine are bounded/]),
    ],
  },
  {
    id: "lru-bounds",
    description: "bounded LRU for renderer caches (entry + byte caps, silent eviction)",
    verify: () => {
      const failures = fileHas("web/src/lib/memory/lru.test.ts", [/LruCache/]);
      try {
        const cache = new LruCache<string, number>(2);
        cache.set("a", 1);
        cache.set("b", 2);
        cache.set("c", 3);
        if (cache.size !== 2 || cache.has("a")) {
          failures.push("LruCache: entry cap not enforced");
        }
        const bytes = new LruCache<number, { w: number }>(100, 100, (v) => v.w);
        bytes.set(1, { w: 60 });
        bytes.set(2, { w: 60 });
        if (bytes.byteSize > 100 || bytes.size !== 1) {
          failures.push("LruCache: byte cap not enforced");
        }
      } catch (error) {
        failures.push(`LruCache functional check threw: ${error}`);
      }
      return failures;
    },
  },
  {
    id: "perf-observe-verdict",
    description: "perf-observe compare verdict contract (0 pass / 1 fail / 3 inconclusive / 2 usage)",
    verify: () => [
      ...sourceHas("scripts/observe/perf.ts", [
        /verdict === "inconclusive"/,
        /return verdict === "pass" \? 0 : verdict === "fail" \? 1 : 3/,
        /inconclusiveReasons\.length > 0 \? "inconclusive"/,
      ]),
      ...fileHas("scripts/observe/perf.test.ts", [/exit 3/, /exit 1/, /exit 0/]),
    ],
  },
  {
    id: "demand-driven-delivery-metrics",
    description: "terminal delivery volume metrics: metricAdd meters, per-phase delivery bytes, attach/detach/op counters, bench legs (#572)",
    verify: () => {
      const failures = [
        ...sourceHas("web/server/bridge/metrics.ts", [/metricAdd\(/, /meters/]),
        ...sourceHas("web/server/client/link.ts", [
          /terminal\.delivery\.bytes/,
          /phase: scrollSeen \? "scroll" : "initial"/,
          /terminal\.link\.open/,
          /terminal\.link\.close/,
        ]),
        ...sourceHas("web/server/bridge/core.ts", [
          /bridge\.terminal\.attach/,
          /bridge\.terminal\.detach/,
          /bridge\.terminal\.op/,
        ]),
        ...sourceHas("scripts/load/perf-bridge.ts", [
          /terminal-io/,
          /meterTotal\(delta, "terminal\.delivery\.bytes"\)/,
          /meters\?: Record<string/,
        ]),
        ...fileHas("scripts/load/perf-bridge.test.ts", [/terminal-io/, /meters/]),
        ...fileHas("web/server/bridge/metrics.test.ts", [/metricAdd/, /meters/]),
      ];
      // Functional proof: a meter accumulates quantity (not duration).
      try {
        metricsReset();
        metricAdd("contract.check.bytes", 100, { phase: "initial" });
        metricAdd("contract.check.bytes", 300, { phase: "initial" });
        const m = metricsSnapshot().meters["contract.check.bytes{phase=initial}"];
        if (!m || m.total !== 400 || m.count !== 2) {
          failures.push("metrics: metricAdd did not accumulate into meters");
        }
        metricsReset();
      } catch (error) {
        failures.push(`metrics functional check threw: ${error}`);
      }
      return failures;
    },
  },
  {
    id: "non-interference-contract",
    description: "multi-client non-interference + hidden-surface gate: takeover flag contract, observer isolation tests, hidden bench leg (#572)",
    verify: () => [
      ...sourceHas("shared/protocol.ts", [/takeover\?: boolean/]),
      ...sourceHas("web/server/bridge/core.ts", [/frame\.takeover === true/]),
      ...sourceHas("web/server/client/link.ts", [/msgAttachTerminal\(terminalId, options\.takeover \?\? false\)/]),
      ...sourceHas("scripts/bench/perf-memory.ts", [
        /hidden/,
        /api\/metrics/,
        /HIDDEN_DELIVERY_MAX_BYTES/,
        /bridgeMetricsDelta/,
      ]),
      ...fileHas("web/server/bridge/core.test.ts", [
        /multi-client non-interference/,
        /attachTakeovers/,
        /OBSERVER-TYPED/,
        /demand-driven delivery/,
      ]),
      ...fileHas("web/server/machine/manager.test.ts", [/machine scoping/, /machine_unavailable/]),
    ],
  },
  {
    id: "assurance-noninterference-handoff",
    description: "assurance contract tests: observe/writable non-interference, operator handoff, viewport-only scroll, O(visible) host scaling (#586)",
    verify: () => [
      // The four #586 contract tests must keep existing — they are the
      // cheap deterministic half of the assurance program; the live legs
      // stay in perf-bridge-load / perf-memory-bench.
      ...fileHas("web/server/bridge/core.test.ts", [
        /non-interference contract: observe cannot move the writable link/,
        /operator handoff: writable follows focus/,
        /local history scroll is viewport-only/,
        /host scaling: cost tracks visible panes/,
      ]),
      // The semantics they pin: observe-mode ops dropped at the slot, and
      // mode negotiation flipping slot.writable on a live slot (#571).
      ...sourceHas("web/server/bridge/core.ts", [
        /!slot\.writable\) return/,
        /existing\.writable = writable/,
      ]),
      ...fileHas("docs/migration/performance-baseline.md", [/#586/]),
    ],
  },
  {
    id: "c5-conformance-corpus",
    description: "H-NI-6 C5 non-interference conformance corpus: JSON bridge attach scenarios + TS adapter (quality/harness/scenarios/bridge, quality/harness/lib/adapters/bridge.ts) — the shared fixture both TS bridge tests and future Rust herdr-bridge tests consume",
    verify: () => {
      const failures = [
        ...sourceHas("quality/harness/lib/adapters/bridge.ts", [
          /createBridgeSession/,
          /deliver_welcome/,
          /bridge_state/,
          /close_client_conn/,
          /inject_event/,
        ]),
        ...sourceHas("quality/harness/lib/runner.ts", [/createBridgeAdapter/]),
        ...fileHas("quality/harness/self.test.ts", [/scenarioFiles/]),
      ];
      // Every corpus scenario must stay a real C5 contract pin: declared
      // contract, ts adapter, and at least one bridge_state expectation.
      const dir = join(REPO_ROOT, "quality/harness/scenarios/bridge");
      if (!existsSync(dir)) {
        failures.push("quality/harness/scenarios/bridge/ missing — C5 corpus gone");
        return failures;
      }
      const files = readdirSync(dir).filter((f) => f.endsWith(".json"));
      if (files.length < 6) {
        failures.push(`quality/harness/scenarios/bridge: only ${files.length} scenarios (need >=6 C5 pins)`);
      }
      for (const f of files) {
        try {
          const sc = JSON.parse(read(join("quality/harness/scenarios/bridge", f))) as {
            contract?: string;
            adapters?: string[];
            steps?: { op?: string; expect?: unknown }[];
          };
          if (sc.contract !== "terminal-noninterference@3") {
            failures.push(`${f}: contract is ${sc.contract}, expected terminal-noninterference@3`);
          }
          if (!sc.adapters?.includes("ts")) failures.push(`${f}: missing ts adapter`);
          if (!sc.adapters?.includes("rust")) {
            failures.push(`${f}: missing rust adapter — herdr-bridge parity dropped`);
          }
          if (!sc.steps?.some((s) => s.op === "bridge_state" && s.expect !== undefined)) {
            failures.push(`${f}: no bridge_state expectation — asserts nothing`);
          }
        } catch (error) {
          failures.push(`${f}: unparseable scenario (${error})`);
        }
      }
      return failures;
    },
  },
  {
    id: "window-activity-operator-gate",
    description: "GUI window inactive/blur releases the operator role and suppresses promotion — no writable attach held for an unseen window (#600 verifying #584)",
    verify: () => [
      ...sourceHas("web/src/lib/desktop/activity.ts", [
        /windowActive/,
        /operatorAfterWindowActivity/,
        /subscribeWindowActivity/,
        /visibilitychange/,
      ]),
      ...sourceHas("web/src/shell/canvas/workspace.tsx", [
        /subscribeWindowActivity/,
        /operatorAfterWindowActivity/,
        /windowActive/,
      ]),
      ...fileHas("web/src/lib/desktop/activity.test.ts", [/windowActive/, /operatorAfterWindowActivity/, /subscribeWindowActivity/]),
    ],
  },
  {
    id: "summary-detail-mode",
    description: "machine_select summary detail mode: unselected hosts get stripped snapshots, no terminal delivery, structure/status flow kept (#585)",
    verify: () => [
      ...sourceHas("shared/protocol.ts", [/machine_select/, /detail\?: "summary"/]),
      ...sourceHas("web/server/bridge/core.ts", [/summarizeSnapshot/, /applyDetail/, /detail === "summary"/]),
      ...sourceHas("web/server/machine/manager.ts", [/detailFor/, /detailMachine/, /selectMachine/]),
      ...fileHas("web/server/bridge/core.test.ts", [/summary detail mode/, /machine_idle/]),
      ...fileHas("web/server/machine/manager.test.ts", [/machine_select detail mode/]),
      ...fileHas("quality/harness/scenarios/bridge/summary_detail_gates.json", [/set_detail/, /summary/]),
    ],
  },
  {
    id: "attach-egress-promotion-bounds",
    description: "AttachEgress promotion buffer: in-order flush behind the writable subscribe, bounded by ops and bytes (#584)",
    verify: () => [
      ...sourceHas("web/src/lib/pane/operator.ts", [
        /ATTACH_PENDING_MAX_OPS\s*=/,
        /ATTACH_PENDING_MAX_BYTES\s*=/,
        /pendingBytes/,
      ]),
      ...fileHas("web/src/lib/pane/operator.test.ts", [/bounded/, /flush/, /promot/]),
    ],
  },
  {
    id: "gpui-report-schema",
    description: "GPUI product-path perf report schema (herdr-t3/perf-gpui v1): validator accepts the canonical sample, rejects doctored reports, budgets stay marked provisional, compare normalizes GPUI legs (#621)",
    verify: () => {
      const failures = [
        ...sourceHas("scripts/schema/perf-gpui.ts", [
          /GPUI_REPORT_FORMAT\s*=\s*"herdr-t3\/perf-gpui"/,
          /GPUI_REPORT_VERSION\s*=\s*1/,
          /export function validateGpuiReport/,
          /provisional.*must be true|must be true.*provisional/,
          /export function sampleGpuiReport/,
        ]),
        ...sourceHas("scripts/observe/perf.ts", [
          /isGpuiReport/,
          /GPUI_METRICS/,
          /kindMismatch/,
        ]),
        ...fileHas("scripts/schema/perf-gpui.test.ts", [/validateGpuiReport/]),
        ...fileHas("scripts/observe/perf.test.ts", [/perf-gpui|gpuiReport/i]),
        ...fileHas("docs/migration/performance-baseline.md", [/perf-gpui/]),
      ];
      // Functional proof: the validator must accept the canonical
      // sample and reject each drift class — a schema check that
      // cannot say no is worse than none.
      try {
        const good = validateGpuiReport(sampleGpuiReport());
        if (good.length > 0) {
          failures.push(`gpui schema: canonical sample rejected: ${good.join("; ")}`);
        }
        const doctored = sampleGpuiReport();
        doctored["format"] = "herdr-t3/perf-frame";
        if (validateGpuiReport(doctored).length === 0) {
          failures.push("gpui schema: wrong format accepted — validator cannot reject");
        }
        const noProv = sampleGpuiReport();
        noProv["budgets"] = { input_paint_p95_ms: 1 };
        if (!validateGpuiReport(noProv).join("\n").includes("provisional")) {
          failures.push("gpui schema: unmarked budgets accepted — provisional gate missing");
        }
        const emptyLegs = sampleGpuiReport();
        emptyLegs["legs"] = {};
        if (validateGpuiReport(emptyLegs).length === 0) {
          failures.push("gpui schema: empty legs accepted");
        }
      } catch (error) {
        failures.push(`gpui schema functional check threw: ${error}`);
      }
      return failures;
    },
  },
  {
    id: "gpui-product-path-bounds",
    description: "GPUI product-path waste/bounds (issue #688): terminal frames skip rebuild_model, render borrows the model, MemoryHost tick uses absolute uptime, detach unregisters probes/shedders + caps detached_outboxes, TerminalSurface dispose releases the data plane, ScheduleFrame coalesces, HistoryPageStore 8 MiB bound is product-path tested",
    verify: () => [
      ...sourceHas("crates/herdr-ui/src/views/app_view.rs", [
        /DETACHED_OUTBOX_MAX/,
        /unregister_memory\(host, &key\)/,
        /memory_epoch/,
        /let model = &self\.model;/,
      ]),
      ...sourceHas("crates/herdr-ui/src/core/bridge_host.rs", [
        /terminal_frames_are_not_model_changes/,
        /model-irrelevant/,
      ]),
      ...sourceHas("crates/terminal-view/src/surface.rs", [
        /pub fn unregister_memory/,
        /pub fn page_store/,
        /detach_viewport_client\(\);\s*\n\s*if let Some\(plane\)/,
      ]),
      ...sourceHas("crates/terminal-render/src/history.rs", [
        /HISTORY_PAGE_STORE_BUDGET_BYTES/,
      ]),
      ...fileHas("crates/terminal-view/tests/data_plane.rs", [
        /HISTORY_PAGE_STORE_BUDGET_BYTES/,
        /dispose_releases_viewport_client_and_page_store/,
        /schedule_frame_actions_coalesce_between_renders/,
      ]),
      ...fileHas("crates/herdr-ui/tests/pane/terminal.rs", [
        /detach_unregisters_memory_probes/,
      ]),
      ...fileHas("docs/migration/performance-baseline.md", [/#688/]),
    ],
  },
  {
    id: "gpui-perf-emitter",
    description: "GPUI perf-gpui emitter (issues #791/#796): HOXAY_PERF_REPORT-gated atomic writer assembles startup/idle/longrun legs plus driver-bracketed storm/switch/terminal_io/hidden workload legs from Forensics perf rings, leg windows and switch-latency samples; HOXAY_PERF_SCENARIO-gated driver drives real select/RPC paths; input→paint window listeners, 1 Hz resource samples, delivery/attach counters and process CPU probe wired",
    verify: () => [
      ...sourceHas("crates/herdr-ui/src/perf/report.rs", [
        /herdr-t3\/perf-gpui/,
        /HOXAY_PERF_REPORT/,
        /pub fn build_report/,
        /pub fn write_report/,
        /"startup"\.into\(\)/,
        /"idle"\.into\(\)/,
        /"longrun"\.into\(\)/,
        /fn workload_leg/,
        /PerfLeg::Storm/,
        /PerfLeg::Switch/,
        /PerfLeg::TerminalIo/,
        /PerfLeg::Hidden/,
        /switch_latency/,
      ]),
      ...sourceHas("crates/herdr-ui/src/perf/driver.rs", [
        /HOXAY_PERF_SCENARIO/,
        /pub fn spawn/,
        /begin_leg_window/,
        /end_leg_window/,
        /note_switch_begin/,
        /driver_select_workspace/,
        /driver_rpc/,
      ]),
      ...sourceHas("crates/herdr-ui/src/debug/forensics.rs", [
        /PERF_FRAME_BUDGET_MS/,
        /pub fn note_input/,
        /pub fn note_resource_sample/,
        /pub fn note_delivery_bytes/,
        /pub fn perf_snapshot/,
        /pub fn begin_leg_window/,
        /pub fn end_leg_window/,
        /pub fn note_switch_begin/,
        /enum PerfLeg/,
      ]),
      ...sourceHas("crates/herdr-ui/src/views/app_view.rs", [
        /PerfReportConfig::from_env/,
        /fn write_perf_report/,
        /on_key_event::<KeyDownEvent>/,
        /perf_driver::spawn/,
        /fn driver_select_workspace/,
        /fn driver_rpc/,
      ]),
      ...sourceHas("crates/herdr-ui/src/core/bridge_host.rs", [
        /note_delivery_bytes/,
        /note_detach/,
      ]),
      ...sourceHas("crates/herdr-ui/src/views/pane_terminal.rs", [
        /note_attach/,
        /note_detach/,
      ]),
      ...sourceHas("crates/terminal-render/src/os_mem.rs", [
        /pub fn process_cpu_time_ms/,
      ]),
      ...fileHas("docs/migration/performance-baseline.md", [/HOXAY_PERF_REPORT/]),
    ],
  },
  {
    id: "ui-verification-budgets",
    description: "UI verification time budgets + independent watchdog + real-machine lease (#416): every wait bounded, hangs fail inside budget, cleanup only touches recorded pids",
    verify: () => [
      ...sourceHas("quality/harness/ui/lib/budget.ts", [
        /class BudgetExceeded/,
        /withTimeout/,
        /waitFor/,
        /readyMs/,
        /scenarioMs/,
        /stepCallMs/,
        /fixtureMs/,
        /runMs/,
      ]),
      ...sourceHas("quality/harness/ui/lib/watchdog.ts", [
        /startWatchdog/,
        /acquireLease/,
        /writeDiagnostics/,
        /readPids/,
      ]),
      ...sourceHas("quality/harness/ui/lib/runner.ts", [
        /withTimeout/,
        /scenarioDeadline/,
        /BudgetExceeded/,
      ]),
      ...sourceHas("quality/harness/ui/adapters/electron.ts", [
        /cdpCallMs/,
        /spawnedAtMs/,
        /readyDeadline/,
        /BudgetExceeded\(`cdp /,
        /fixtureMs/,
        /api\/health/,
        /measuredReadyMs/,
      ]),
      ...sourceHas("quality/harness/ui/run.ts", [
        /UI_ELECTRON_SPAWN_MS/,
        /ready_ms/,
        /harness_ms/,
      ]),
      ...sourceHas("scripts/electron/ui.sh", [
        /watchdog-cli\.ts/,
        /lease-file|LEASE_ARGS/,
        /pids-file/,
        /record_pid/,
        /ELECTRON_SPAWN_MS/,
        /reap-cli\.ts/,
        /UI_ELECTRON_SPAWN_MS/,
      ]),
      ...sourceHas("quality/harness/ui/lib/watchdog.ts", [
        /openSync\(path, "wx"\)/,
        /defaultLeasePath/,
        /collectTree/,
        /reapRecorded/,
        /Win32_Process/,
      ]),
      ...sourceHas("quality/harness/ui/reap-cli.ts", [/reapRecorded/, /pids-file/]),
      ...fileHas("quality/harness/ui/lib/budget.test.ts", [
        /BudgetExceeded/,
        /startWatchdog/,
        /acquireLease/,
        /hung/,
        /collectTree/,
        /reapRecorded/,
      ]),
    ],
  },
  {
    id: "committed-baselines",
    description: "committed perf baselines for the RC compare leg (quality/perf-reports/)",
    verify: () => {
      const dir = join(REPO_ROOT, "quality", "perf-reports");
      if (!existsSync(dir)) return ["quality/perf-reports/ missing — no committed baselines"];
      const files: string[] = [];
      const walk = (d: string, rel: string) => {
        for (const e of readdirSync(d, { withFileTypes: true })) {
          const p = join(d, e.name);
          const r = rel ? `${rel}/${e.name}` : e.name;
          if (e.isDirectory()) walk(p, r);
          else files.push(r);
        }
      };
      walk(dir, "");
      const failures: string[] = [];
      if (!files.some((f) => /(^|\/)(mem\/|mem-|baseline)/.test(f) && f.endsWith(".json"))) {
        failures.push("quality/perf-reports: no memory-baseline report (baseline-*/mem-*.json)");
      }
      if (!files.some((f) => f.includes("frame") && f.endsWith(".json"))) {
        failures.push("quality/perf-reports: no frame-bench report (frame-*.json)");
      }
      return failures;
    },
  },
];

function run(): number {
  let failed = 0;
  for (const piece of PIECES) {
    const failures = piece.verify();
    if (failures.length === 0) {
      console.log(`ok      ${piece.id}: ${piece.description}`);
    } else {
      failed++;
      console.error(`FAIL    ${piece.id}: ${piece.description}`);
      for (const f of failures) console.error(`        - ${f}`);
    }
  }
  if (failed > 0) {
    console.error(`\n${failed}/${PIECES.length} performance contract pieces failed`);
    return 1;
  }
  console.log(`\nall ${PIECES.length} performance contract pieces intact`);
  return 0;
}

/**
 * Self-test: prove the check can actually say no. The pure pattern
 * matcher must reject doctored source, and every contract piece's
 * verify() must be a function returning a string list — a checker that
 * cannot fail is worse than no checker.
 */
function selfTest(): number {
  let bad = 0;
  const intact = "const SLOT_QUEUE_MAX_OPS = 512; const SLOT_QUEUE_MAX_BYTES = 8 * 1024 * 1024;";
  const doctored = "// contract removed\n";
  if (matchPatterns(intact, [/SLOT_QUEUE_MAX_OPS\s*=/], "t").length !== 0) {
    console.error("self-test: matcher rejected intact source");
    bad++;
  }
  if (matchPatterns(doctored, [/SLOT_QUEUE_MAX_OPS\s*=/], "t").length === 0) {
    console.error("self-test: matcher accepted doctored source — check cannot fail");
    bad++;
  }
  for (const piece of PIECES) {
    if (typeof piece.verify !== "function") {
      console.error(`self-test: ${piece.id} has no verify()`);
      bad++;
    }
  }
  // The gpui-report-schema piece's functional core: the validator the
  // checker wires in must reject a doctored report, or the piece
  // cannot fail.
  const doctoredGpui = sampleGpuiReport();
  doctoredGpui["format"] = "herdr-t3/perf-frame";
  if (validateGpuiReport(doctoredGpui).length === 0) {
    console.error("self-test: gpui schema validator accepted a doctored report — check cannot fail");
    bad++;
  }
  if (bad > 0) return 1;
  console.log(`self-test: rejection paths verified (${PIECES.length} pieces)`);
  return 0;
}

if (import.meta.main) {
  process.exit(process.argv.includes("--self-test") ? selfTest() : run());
}
