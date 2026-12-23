/**
 * Plugin contract conformance suite (issue #555, ADR-0011).
 *
 * Replays `../../../docs/migration/contracts/boundary/plugins-conformance.json`
 * — recorded plugin_list/plugin_call exchanges at the upstream
 * boundary (herdr v0.9.5 + hoxay-plugins @ 359593d8) — through the TS
 * `PluginService`. The Rust counterpart
 * (`../../crates/herdr-bridge/tests/plugin_contract.rs`) replays the same
 * file, so both implementations must produce identical results for
 * identical upstream bytes. Field-level drift is separately pinned by
 * `../../scripts/check/plugin-contract.ts` against
 * `plugins-boundary.contract.json`.
 */
import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import {
  PluginService,
  type PluginExecOptions,
  type PluginExecOutcome,
  type PluginHost,
} from "./host.ts";
import { HerdrError } from "../herdr/client.ts";
import { pluginHerdrSkew, type PluginListEntry } from "../../../shared/protocol.ts";

const CONF_PATH = "../../../docs/migration/contracts/boundary/plugins-conformance.json";

interface ExecStep {
  argv_contains: string[];
  exit?: number | null;
  timed_out?: boolean;
  spawn_error?: string;
  stdout?: unknown;
  stderr?: unknown;
}

interface ExecExpect {
  argv_contains: string[];
  cwd?: string;
  stdin?: string;
}

interface SkewCheck {
  plugin_id: string;
  host_version: string;
  expect_detail: string | null;
}

interface ConformanceCase {
  id: string;
  request: {
    type: "plugin_list" | "plugin_call";
    plugin?: string;
    command?: string;
    args?: string[];
    stdin?: string;
    timeout_ms?: number | null;
  };
  host_available?: boolean;
  host_execs?: ExecStep[];
  expect?: {
    ok?: boolean;
    result?: unknown;
    error?: { code?: string; message?: string; fields?: Record<string, unknown> };
  };
  expect_execs?: ExecExpect[];
  skew?: SkewCheck[];
}

interface ConformanceFile {
  format: string;
  version: number;
  cases: ConformanceCase[];
}

const conformance = JSON.parse(
  readFileSync(new URL(CONF_PATH, import.meta.url), "utf8"),
) as ConformanceFile;

/** Serialize a fixture stdout/stderr value: strings pass through raw,
 *  objects/arrays become compact JSON (what a real CLI would print). */
function emit(value: unknown): string {
  if (value === undefined || value === null) return "";
  return typeof value === "string" ? value : JSON.stringify(value);
}

function scriptedHost(
  steps: ExecStep[],
): PluginHost & { calls: string[][]; options: PluginExecOptions[] } {
  const calls: string[][] = [];
  const options: PluginExecOptions[] = [];
  return {
    calls,
    options,
    async exec(argv: string[], execOptions: PluginExecOptions): Promise<PluginExecOutcome> {
      calls.push([...argv]);
      options.push(execOptions);
      const step = steps.find((s) => s.argv_contains.every((t) => argv.includes(t)));
      if (!step) {
        return { code: 127, stdout: "", stderr: `no scripted exec for ${argv.join(" ")}`, timedOut: false };
      }
      if (step.timed_out === true) {
        return { code: null, stdout: "", stderr: "", timedOut: true };
      }
      const code = step.exit === null || step.exit === undefined ? null : step.exit;
      return {
        code,
        stdout: emit(step.stdout),
        stderr: emit(step.stderr),
        timedOut: false,
        ...(code === null ? { error: step.spawn_error ?? "spawn failed" } : {}),
      };
    },
  };
}

function hostFor(testCase: ConformanceCase): PluginHost | null {
  if (testCase.host_available === false) return null;
  return scriptedHost(testCase.host_execs ?? []);
}

describe("plugin contract conformance: recorded upstream exchanges (issue #555)", () => {
  expect(conformance.format).toBe("hoxay/plugin-contract-conformance");
  expect(conformance.version).toBe(1);
  expect(conformance.cases.length).toBeGreaterThan(0);

  for (const testCase of conformance.cases) {
    test(testCase.id, async () => {
      const host = hostFor(testCase);
      const service = new PluginService(async () => host);
      const req = testCase.request;

      let result: unknown;
      let error: HerdrError | undefined;
      try {
        if (req.type === "plugin_list") {
          result = await service.listPlugins("m");
        } else {
          result = await service.call("m", {
            plugin: req.plugin as string,
            command: req.command as string,
            args: req.args,
            stdin: req.stdin,
            timeoutMs: req.timeout_ms ?? undefined,
          });
        }
      } catch (e) {
        error = e as HerdrError;
      }

      const expectSpec = testCase.expect ?? {};
      if (expectSpec.ok === true) {
        expect(error, `expected success, got ${error?.code}: ${error?.message}`).toBeUndefined();
        expect(result).toEqual(expectSpec.result);
      } else if (expectSpec.ok === false) {
        expect(error, "expected a HerdrError").toBeInstanceOf(HerdrError);
        expect(error?.code).toBe(expectSpec.error?.code);
        expect(error?.message).toBe(expectSpec.error?.message);
        if (expectSpec.error?.fields !== undefined) {
          expect(error?.fields).toEqual(expectSpec.error.fields);
        } else {
          expect(error?.fields).toBeUndefined();
        }
      } else {
        throw new Error(`case ${testCase.id}: expect.ok missing`);
      }

      // Optional exec assertions: argv tokens, cwd and stdin payload.
      if (host !== null && testCase.expect_execs !== undefined) {
        const recorded = (host as PluginHost & { calls: string[][]; options: PluginExecOptions[] });
        for (const want of testCase.expect_execs) {
          const index = recorded.calls.findIndex(
            (argv, i) =>
              want.argv_contains.every((t) => argv.includes(t)) &&
              (want.cwd === undefined || recorded.options[i]?.cwd === want.cwd) &&
              (want.stdin === undefined || (recorded.options[i]?.stdin ?? null) === want.stdin),
          );
          expect(
            index,
            `no exec matched ${JSON.stringify(want)}; recorded ${JSON.stringify(recorded.calls)}`,
          ).toBeGreaterThanOrEqual(0);
        }
      }

      // Optional version-skew assertions against the plugin_list result.
      if (testCase.skew !== undefined && expectSpec.ok === true) {
        const plugins = (result as { plugins: PluginListEntry[] }).plugins;
        for (const check of testCase.skew) {
          const entry = plugins.find((p) => p.plugin_id === check.plugin_id);
          expect(entry, `skew check: no entry ${check.plugin_id}`).toBeDefined();
          expect(pluginHerdrSkew(entry as PluginListEntry, check.host_version)).toBe(
            check.expect_detail,
          );
        }
      }
    });
  }
});
