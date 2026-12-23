#!/usr/bin/env bun
/**
 * Upstream plugin contract drift check (issue #555, program #424/#529,
 * ADR-0011).
 *
 * `docs/migration/contracts/boundary/plugins-contract.json` is the
 * machine-readable snapshot of the upstream plugin contract audited
 * against herdr v0.9.5 + hoxay-plugins @ 359593d8 (see
 * plugins-boundary.md "Pinned upstream contract + drift procedure").
 * This check fails loudly when either implementation drifts away from
 * the pinned contract:
 *
 *   - shared/protocol.ts      — PluginListEntry fields, plugin_list /
 *                               plugin_call frame fields + bounds,
 *                               rpc_result error shape
 *   - web/server/plugins/host.ts       — forwarded entry fields, exec argv,
 *                               bridge error codes, capability gating,
 *                               PLUGIN_ENV_SCRUB, error-field boundary
 *   - crates/protocol-codec   — ClientFrame plugin_list/plugin_call
 *                               variants + identical bounds
 *   - crates/herdr-bridge     — PluginListEntry fields/to_json, error
 *                               codes, PLUGIN_ENV_SCRUB, error-field
 *                               boundary, capability gating
 *
 * It also verifies the conformance fixture
 * (plugins-conformance.json) still parses and is still
 * consumed by both test suites — a fixture nobody runs pins nothing.
 *
 * Usage: bun scripts/check/plugin-contract.ts [--self-test]
 */
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

const REPO_ROOT = join(import.meta.dir, "../..");
const SPEC_REL = "docs/migration/contracts/boundary/plugins-contract.json";
const CONF_REL = "docs/migration/contracts/boundary/plugins-conformance.json";

const IMPL = {
  protocolTs: "shared/protocol.ts",
  pluginsTs: "web/server/plugins/host.ts",
  codecRs: "crates/protocol-codec/src/lib.rs",
  bridgeRs: "crates/herdr-bridge/src/plugins.rs",
} as const;

const CONSUMERS = {
  ts: "web/server/plugins/contract.test.ts",
  rs: "crates/herdr-bridge/tests/plugin_contract.rs",
} as const;

/* ------------------------------------------------------------------ */
/* Spec types (only the parts the check consumes)                       */
/* ------------------------------------------------------------------ */

interface SpecField {
  name: string;
  required: boolean;
}

interface ContractSpec {
  format: string;
  version: number;
  pinned: { herdr_tag: string; herdr_plugins_commit: string };
  plugin_list: {
    discovery_argv: string[];
    entry_fields: SpecField[];
  };
  plugin_call: {
    exec_argv: string[];
    frame_fields: Record<string, SpecField[]>;
    bounds: Record<string, number | boolean>;
  };
  capability_document: {
    contract_field: string;
    command_fields: string[];
  };
  bridge_error_codes: string[];
  rpc_result_error: { required: string[]; optional: string[] };
  plugin_error_fields: {
    reserved: string[];
    allowlist: string[];
    bounds: Record<string, number>;
  };
  env_scrub: string[];
}

interface ConformanceCase {
  id: string;
  request: { type: string };
  host_available?: boolean;
  host_execs?: unknown[];
  expect?: { ok?: boolean; result?: unknown; error?: { code?: string } };
}

/* ------------------------------------------------------------------ */
/* Source extraction helpers                                            */
/* ------------------------------------------------------------------ */

/**
 * Skip a quoted literal starting at src[i] (`"`, `'`, or `` ` ``).
 * Returns the index just past the closing quote, or src.length when
 * unterminated. Char literals are only treated as quotes for `'` when
 * they look like `'x'`/`'\n'` so Rust lifetimes (`'static`) pass through.
 */
function skipQuoted(src: string, i: number): number {
  const quote = src[i] as string;
  if (quote === "'") {
    // Char literal: 'x' or '\n'/'\'' forms only — otherwise it's a
    // lifetime or apostrophe in a comment; leave it alone.
    const next = src[i + 1];
    const after = src[i + 2];
    if (next === "\\" && src[i + 3] === "'") return i + 4;
    if (after === "'" && next !== undefined) return i + 3;
    return i + 1;
  }
  let j = i + 1;
  while (j < src.length) {
    if (src[j] === "\\") {
      j += 2;
      continue;
    }
    if (src[j] === quote) return j + 1;
    j++;
  }
  return src.length;
}

/**
 * Return the inner text of the balanced bracket block whose opening
 * bracket is at `openIdx`. Strings and comments are skipped so brackets
 * inside them cannot miscount depth. Null when unbalanced.
 */
function balancedBlock(src: string, openIdx: number, open: string, close: string): string | null {
  if (src[openIdx] !== open) return null;
  let depth = 0;
  for (let i = openIdx; i < src.length; i++) {
    const c = src[i];
    if (c === '"' || c === "'" || c === "`") {
      i = skipQuoted(src, i) - 1;
      continue;
    }
    if (c === "/" && src[i + 1] === "/") {
      const nl = src.indexOf("\n", i + 2);
      i = nl < 0 ? src.length : nl;
      continue;
    }
    if (c === "/" && src[i + 1] === "*") {
      const end = src.indexOf("*/", i + 2);
      i = end < 0 ? src.length : end + 1;
      continue;
    }
    if (c === open) depth++;
    else if (c === close) {
      depth--;
      if (depth === 0) return src.slice(openIdx + 1, i);
    }
  }
  return null;
}

/**
 * Extract the string literals of a constant array declaration:
 * `const NAME = [ ... ]`, `const NAME = new Set([ ... ])` (TS) or
 * `const NAME: &[&str] = &[ ... ]` (Rust). The marker is anchored to a
 * `const` declaration so doc-comment mentions cannot be mistaken for
 * the definition.
 */
function extractLiteralArray(src: string, marker: string): string[] | null {
  const re = new RegExp(
    `const\\s+${marker}[^=\\n]*=\\s*(?:new Set\\(\\s*)?&?\\s*\\[`,
  );
  const m = re.exec(src);
  if (m === null) return null;
  const open = m.index + m[0].length - 1;
  const inner = balancedBlock(src, open, "[", "]");
  if (inner === null) return null;
  const noComments = inner.replace(/\/\/[^\n]*/g, "").replace(/\/\*[\s\S]*?\*\//g, "");
  const out: string[] = [];
  const strRe = /"((?:[^"\\]|\\.)*)"/g;
  let match: RegExpExecArray | null;
  while ((match = strRe.exec(noComments)) !== null) {
    out.push(match[1]!.replace(/\\(.)/g, "$1"));
  }
  return out;
}

/** Text between `startMarker` and the next `endMarker` (exclusive). */
function section(src: string, startMarker: string, endMarker: string): string | null {
  const s = src.indexOf(startMarker);
  if (s < 0) return null;
  const e = src.indexOf(endMarker, s + startMarker.length);
  if (e < 0) return null;
  return src.slice(s, e);
}

/**
 * The `{ ... }` member block of a TS discriminated-union frame: from the
 * `{` preceding `type: "<tag>"` to the first `};` after it.
 */
function tsFrameMember(src: string, tag: string): string | null {
  const pos = src.indexOf(`type: "${tag}"`);
  if (pos < 0) return null;
  const open = src.lastIndexOf("{", pos);
  if (open < 0) return null;
  const end = src.indexOf("};", pos);
  if (end < 0) return null;
  return src.slice(open, end + 2);
}

/** Normalize a numeric literal for bound comparison: strip `_` and a trailing `.0`. */
function normNum(raw: string): string {
  let v = raw.replace(/_/g, "");
  if (v.endsWith(".0")) v = v.slice(0, -2);
  return v;
}

function fieldPresent(block: string, field: SpecField, style: "ts" | "rust"): boolean {
  const name = field.name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const anyRe = new RegExp(`\\b${name}\\s*\\??\\s*:`);
  if (!anyRe.test(block)) return false;
  if (style === "ts") {
    const optRe = new RegExp(`\\b${name}\\?\\s*:`);
    return field.required ? !optRe.test(block) : optRe.test(block);
  }
  // Rust enum/struct fields: optional ones are `Option<...>`.
  const optRe = new RegExp(`\\b${name}\\s*:\\s*Option<`);
  return field.required ? !optRe.test(block) : optRe.test(block);
}

function sortedEq(a: string[], b: string[]): boolean {
  if (a.length !== b.length) return false;
  const sa = [...a].sort();
  const sb = [...b].sort();
  return sa.every((v, i) => v === sb[i]);
}

/* ------------------------------------------------------------------ */
/* The checks                                                           */
/* ------------------------------------------------------------------ */

function runChecks(
  spec: ContractSpec,
  confText: string,
  src: Record<string, string>,
): string[] {
  const failures: string[] = [];
  const bad = (piece: string, why: string) => failures.push(`${piece}: ${why}`);

  /* ---- spec sanity ---- */
  if (spec.format !== "hoxay/plugin-contract-spec" || spec.version !== 1) {
    bad("spec", `unexpected format/version ${spec.format}@${spec.version}`);
  }
  if (!spec.pinned?.herdr_tag || !spec.pinned?.herdr_plugins_commit) {
    bad("spec", "missing pinned upstream versions");
  }

  const { protocolTs, pluginsTs, codecRs, bridgeRs } = src;

  /* ---- plugin_list entry fields ---- */
  const entryFields = spec.plugin_list.entry_fields;
  // TS interface PluginListEntry { ... }
  const ifaceOpen = protocolTs.indexOf("interface PluginListEntry");
  const ifaceInner =
    ifaceOpen >= 0 ? balancedBlock(protocolTs, protocolTs.indexOf("{", ifaceOpen), "{", "}") : null;
  if (ifaceInner === null) {
    bad("plugin_list.entry_fields", "PluginListEntry interface not found in shared/protocol.ts");
  } else {
    for (const f of entryFields) {
      if (!fieldPresent(ifaceInner, f, "ts")) {
        bad("plugin_list.entry_fields", `shared/protocol.ts PluginListEntry missing ${f.required ? "required" : "optional"} field ${f.name}`);
      }
    }
  }
  // web/server/plugins/host.ts forwarding block
  const fwdStart = pluginsTs.indexOf("const plugins: PluginListEntry[] = [];");
  const fwdEnd = pluginsTs.indexOf("const result: PluginListResult", fwdStart);
  const fwdBlock = fwdStart >= 0 && fwdEnd > fwdStart ? pluginsTs.slice(fwdStart, fwdEnd) : null;
  if (fwdBlock === null) {
    bad("plugin_list.entry_fields", "entry forwarding block not found in web/server/plugins/host.ts");
  } else {
    for (const f of entryFields) {
      if (!new RegExp(`\\b${f.name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\b`).test(fwdBlock)) {
        bad("plugin_list.entry_fields", `web/server/plugins/host.ts does not forward ${f.name}`);
      }
    }
  }
  // Rust PluginListEntry struct + to_json
  const rsStructOpen = bridgeRs.indexOf("pub struct PluginListEntry");
  const rsStructInner =
    rsStructOpen >= 0 ? balancedBlock(bridgeRs, bridgeRs.indexOf("{", rsStructOpen), "{", "}") : null;
  if (rsStructInner === null) {
    bad("plugin_list.entry_fields", "PluginListEntry struct not found in crates/herdr-bridge/src/plugins.rs");
  } else {
    for (const f of entryFields) {
      const name = f.name;
      const present = new RegExp(`\\bpub ${name}\\s*:`).test(rsStructInner);
      const opt = new RegExp(`\\bpub ${name}\\s*:\\s*Option<`).test(rsStructInner);
      if (!present || (f.required && opt) || (!f.required && !opt)) {
        bad("plugin_list.entry_fields", `crates PluginListEntry ${name} required=${f.required} mismatch`);
      }
    }
  }
  const toJsonStart = bridgeRs.indexOf("impl PluginListEntry");
  const toJsonEnd = bridgeRs.indexOf("pub struct PluginListResult", toJsonStart);
  const toJsonBlock = toJsonStart >= 0 && toJsonEnd > toJsonStart ? bridgeRs.slice(toJsonStart, toJsonEnd) : null;
  if (toJsonBlock === null) {
    bad("plugin_list.entry_fields", "PluginListEntry::to_json not found");
  } else {
    for (const f of entryFields) {
      if (!toJsonBlock.includes(`"${f.name}"`)) {
        bad("plugin_list.entry_fields", `PluginListEntry::to_json does not emit "${f.name}"`);
      }
    }
  }

  /* ---- plugin_call / plugin_list frame fields + bounds ---- */
  // TS: discriminated-union member blocks in shared/protocol.ts
  for (const [frameKind, fields] of Object.entries(spec.plugin_call.frame_fields)) {
    const member = tsFrameMember(protocolTs, frameKind);
    if (member === null) {
      bad("plugin_call.frame", `shared/protocol.ts has no ${frameKind} frame member`);
    } else {
      for (const f of fields) {
        if (!fieldPresent(member, f, "ts")) {
          bad("plugin_call.frame", `shared/protocol.ts ${frameKind} ${f.required ? "required" : "optional"} field ${f.name} drifted`);
        }
      }
    }
    // Rust: enum variant inside `pub enum ClientFrame` (serde snake_case).
    const variantName = frameKind === "plugin_list" ? "PluginList" : "PluginCall";
    const enumStart = codecRs.indexOf("pub enum ClientFrame");
    const variantMarker = `${variantName} {`;
    const vpos = codecRs.indexOf(variantMarker, enumStart);
    const vend = vpos >= 0 ? balancedBlock(codecRs, codecRs.indexOf("{", vpos), "{", "}") : null;
    if (vend === null) {
      bad("plugin_call.frame", `protocol-codec ClientFrame::${variantName} not found`);
    } else {
      for (const f of fields) {
        if (!fieldPresent(vend, f, "rust")) {
          bad("plugin_call.frame", `protocol-codec ${variantName} ${f.required ? "required" : "optional"} field ${f.name} drifted`);
        }
      }
    }
  }
  // Bounds: every numeric bound must appear (underscore/.0-normalized)
  // inside the plugin_call validation section of BOTH validators.
  const tsCallSection = section(protocolTs, 'case "plugin_call":', "default:");
  const rsCallSection = section(codecRs, 'Some("plugin_call")', "_ => false");
  if (tsCallSection === null) bad("plugin_call.bounds", "plugin_call validator section not found in shared/protocol.ts");
  if (rsCallSection === null) bad("plugin_call.bounds", "plugin_call validator arm not found in protocol-codec");
  const boundEntries = Object.entries(spec.plugin_call.bounds).filter(
    (e): e is [string, number] => typeof e[1] === "number",
  );
  for (const [label, sectionText, side] of [
    ["shared/protocol.ts", tsCallSection, "ts"],
    ["protocol-codec", rsCallSection, "rust"],
  ] as const) {
    if (sectionText === null) continue;
    const nums = new Set(
      [...sectionText.matchAll(/\d[\d_]*(?:\.\d+)?/g)].map((m) => normNum(m[0])),
    );
    for (const [name, value] of boundEntries) {
      if (!nums.has(String(value))) {
        bad("plugin_call.bounds", `${label}: bound ${name}=${value} no longer present in plugin_call validator`);
      }
    }
    if (spec.plugin_call.bounds.args_no_nul === true) {
      const nul = side === "ts" ? sectionText.includes("\\0") : sectionText.includes("\\0");
      if (!nul) bad("plugin_call.bounds", `${label}: NUL-byte rejection for args missing`);
    }
  }

  /* ---- capability document gating ---- */
  for (const [label, text] of [
    ["web/server/plugins/host.ts", pluginsTs],
    ["crates/herdr-bridge/src/plugins.rs", bridgeRs],
  ] as const) {
    for (const marker of [
      `"${spec.capability_document.contract_field}"`,
      ...spec.capability_document.command_fields.map((f) => `"${f}"`),
      "plugin_incompatible",
      "plugin_unsupported_command",
    ]) {
      if (!text.includes(marker)) {
        bad("capability.gating", `${label} missing contract marker ${marker}`);
      }
    }
  }

  /* ---- bridge error codes ---- */
  for (const code of spec.bridge_error_codes) {
    for (const [label, text] of [
      ["web/server/plugins/host.ts", pluginsTs],
      ["crates/herdr-bridge/src/plugins.rs", bridgeRs],
    ] as const) {
      if (!text.includes(`"${code}"`)) {
        bad("bridge_error_codes", `${label} no longer emits "${code}"`);
      }
    }
  }

  /* ---- rpc_result error shape ---- */
  // Section-scoped (not tsFrameMember): the inline `error?: {...}` type
  // contains an early `};` that would truncate the member block.
  const rpcSection = section(protocolTs, 'type: "rpc_result"', 'type: "terminal_data"');
  if (rpcSection === null) {
    bad("rpc_result.error", "rpc_result frame member not found in shared/protocol.ts");
  } else {
    for (const f of spec.rpc_result_error.required) {
      if (!new RegExp(`\\b${f}\\s*:`).test(rpcSection)) {
        bad("rpc_result.error", `rpc_result missing required error field context for ${f}`);
      }
    }
    if (!/error\?:\s*\{[^}]*code:\s*string[^}]*message:\s*string/.test(rpcSection)) {
      bad("rpc_result.error", "rpc_result.error shape drifted (expected { code: string; message: string; ... })");
    }
    for (const f of spec.rpc_result_error.optional) {
      if (!new RegExp(`\\b${f}\\??\\s*:`).test(rpcSection)) {
        bad("rpc_result.error", `rpc_result.error optional field ${f} missing`);
      }
    }
  }
  const rpcErrOpen = codecRs.indexOf("pub struct RpcError");
  const rpcErrInner =
    rpcErrOpen >= 0 ? balancedBlock(codecRs, codecRs.indexOf("{", rpcErrOpen), "{", "}") : null;
  if (rpcErrInner === null) {
    bad("rpc_result.error", "RpcError struct not found in protocol-codec");
  } else {
    for (const f of [...spec.rpc_result_error.required, ...spec.rpc_result_error.optional]) {
      if (!new RegExp(`\\bpub ${f}\\s*:`).test(rpcErrInner)) {
        bad("rpc_result.error", `protocol-codec RpcError missing field ${f}`);
      }
    }
  }

  /* ---- plugin error-field boundary (issue #257) ---- */
  for (const [label, text] of [
    ["web/server/plugins/host.ts", pluginsTs],
    ["crates/herdr-bridge/src/plugins.rs", bridgeRs],
  ] as const) {
    const reserved = extractLiteralArray(text, "ERROR_FIELD_RESERVED");
    const allowlist = extractLiteralArray(text, "ERROR_FIELD_ALLOWLIST");
    if (reserved === null || !sortedEq(reserved, spec.plugin_error_fields.reserved)) {
      bad("error_fields.reserved", `${label} ERROR_FIELD_RESERVED drifted from spec`);
    }
    if (allowlist === null || !sortedEq(allowlist, spec.plugin_error_fields.allowlist)) {
      bad("error_fields.allowlist", `${label} ERROR_FIELD_ALLOWLIST drifted from spec`);
    }
    for (const [name, value] of Object.entries(spec.plugin_error_fields.bounds)) {
      // Constants may be literal or a simple `N * M` expression
      // (`8 * 1024`); evaluate digits/*/whitespace only — never eval().
      const constName = `MAX_ERROR_${name.replace(/^max_/, "").toUpperCase()}`;
      const re = new RegExp(`${constName}\\b[^\\n=]*=\\s*([0-9][0-9\\s*]*)`);
      const m = re.exec(text);
      const evaluated = m?.[1] !== undefined
        ? m[1].split("*").reduce((acc, part) => acc * Number(part.trim()), 1)
        : Number.NaN;
      if (!Number.isFinite(evaluated) || evaluated !== value) {
        bad("error_fields.bounds", `${label}: ${constName} no longer equals ${value}`);
      }
    }
  }

  /* ---- env scrub ---- */
  for (const [label, text] of [
    ["web/server/plugins/host.ts", pluginsTs],
    ["crates/herdr-bridge/src/plugins.rs", bridgeRs],
  ] as const) {
    const scrub = extractLiteralArray(text, "PLUGIN_ENV_SCRUB");
    if (scrub === null || !sortedEq(scrub, spec.env_scrub)) {
      bad("env_scrub", `${label} PLUGIN_ENV_SCRUB drifted from spec`);
    }
  }

  /* ---- exec argv contract ---- */
  if (!pluginsTs.includes('"plugin", "list", "--json"')) {
    bad("exec_argv", "web/server/plugins/host.ts discovery argv drifted");
  }
  if (!bridgeRs.includes('"plugin".to_string(), "list".to_string(), "--json".to_string()')) {
    bad("exec_argv", "crates/herdr-bridge discovery argv drifted");
  }
  if (!pluginsTs.includes("pluginCliArgv") || !pluginsTs.includes("/bin/")) {
    bad("exec_argv", "web/server/plugins/host.ts contract exec argv drifted");
  }
  if (!bridgeRs.includes("plugin_cli_argv") || !bridgeRs.includes("/bin/")) {
    bad("exec_argv", "crates/herdr-bridge contract exec argv drifted");
  }
  // Issue #1082: a plugin install that predates the native-binary layout
  // still carries only `src/cli.ts`. The Electron bridge must keep a
  // fallback for it — dropping the fallback makes every capability probe
  // fail for those installs and takes all plugin surfaces down with it.
  if (!pluginsTs.includes('"bun", "run", "src/cli.ts"')) {
    bad("exec_argv", "web/server/plugins.ts legacy plugin layout fallback drifted (issue #1082)");
  }

  /* ---- conformance fixture integrity + consumers ---- */
  let conf: { cases?: ConformanceCase[] } | null = null;
  try {
    conf = JSON.parse(confText) as { cases?: ConformanceCase[] };
  } catch (error) {
    bad("conformance", `unparseable: ${error}`);
  }
  if (conf !== null) {
    const cases = conf.cases ?? [];
    if (cases.length === 0) {
      bad("conformance", "no cases — fixture pins nothing");
    }
    const ids = new Set<string>();
    for (const c of cases) {
      if (typeof c.id !== "string" || ids.has(c.id)) {
        bad("conformance", `duplicate/missing case id ${String(c.id)}`);
      }
      ids.add(c.id);
      if (c.request?.type !== "plugin_list" && c.request?.type !== "plugin_call") {
        bad("conformance", `${c.id}: unknown request type ${String(c.request?.type)}`);
      }
      if (c.expect?.ok === false && typeof c.expect.error?.code !== "string") {
        bad("conformance", `${c.id}: ok:false expectation lacks error.code`);
      }
      if (c.expect?.ok === true && !("result" in (c.expect ?? {}))) {
        bad("conformance", `${c.id}: ok:true expectation lacks result`);
      }
    }
    // Every spec bridge error code should be exercised by at least one
    // fixture case — a code the fixture never produces is unverified.
    const exercised = new Set(
      cases.filter((c) => c.expect?.ok === false).map((c) => c.expect?.error?.code),
    );
    for (const code of spec.bridge_error_codes) {
      if (!exercised.has(code)) {
        bad("conformance", `bridge error code ${code} has no fixture case`);
      }
    }
  }
  for (const [side, rel] of Object.entries(CONSUMERS)) {
    const text = src[side];
    if (text === undefined || !text.includes("plugins-conformance.json")) {
      bad("conformance.consumers", `${rel} does not reference the conformance fixture`);
    }
  }

  return failures;
}

/* ------------------------------------------------------------------ */
/* Entry points                                                         */
/* ------------------------------------------------------------------ */

function loadInputs(): { spec: ContractSpec; confText: string; src: Record<string, string> } {
  const spec = JSON.parse(readFileSync(join(REPO_ROOT, SPEC_REL), "utf8")) as ContractSpec;
  const confText = readFileSync(join(REPO_ROOT, CONF_REL), "utf8");
  const src: Record<string, string> = {};
  for (const [key, rel] of Object.entries({ ...IMPL, ...CONSUMERS })) {
    const path = join(REPO_ROOT, rel);
    if (!existsSync(path)) throw new Error(`missing source file ${rel}`);
    src[key] = readFileSync(path, "utf8");
  }
  return { spec, confText, src };
}

function run(): number {
  const { spec, confText, src } = loadInputs();
  const failures = runChecks(spec, confText, src);
  if (failures.length > 0) {
    console.error(`plugin contract drift check FAILED (${failures.length}):`);
    for (const f of failures) console.error(`  - ${f}`);
    return 1;
  }
  console.log("plugin contract drift check: all pinned contract pieces intact");
  return 0;
}

/**
 * Self-test: prove the check can say no. Each doctored input must
 * produce a failure in the expected piece — a drift check that cannot
 * fail is worse than none.
 */
function selfTest(): number {
  const { spec, confText, src } = loadInputs();
  const sources = src;
  let bad = 0;
  const expectFail = (label: string, mutate: (s: Record<string, string>) => void, needle: string) => {
    const doctored = { ...sources };
    mutate(doctored);
    const failures = runChecks(spec, confText, doctored);
    if (failures.length === 0) {
      console.error(`self-test: ${label} produced no failures — check cannot fail`);
      bad++;
    } else if (!failures.some((f) => f.includes(needle))) {
      console.error(`self-test: ${label} failed but not on ${needle}: ${failures.join("; ")}`);
      bad++;
    }
  };

  expectFail(
    "dropped bridge error code",
    (s) => {
      s["pluginsTs"] = s["pluginsTs"].replaceAll('"plugin_disabled"', '"plugin_disabled_x"');
    },
    "plugin_disabled",
  );
  expectFail(
    "drifted plugin_call bound",
    (s) => {
      s["protocolTs"] = s["protocolTs"].replace("frame[\"plugin\"].length <= 128", "frame[\"plugin\"].length <= 256");
    },
    "plugin_call.bounds",
  );
  expectFail(
    "dropped env scrub entry",
    (s) => {
      s["pluginsTs"] = s["pluginsTs"].replace('  "HERDR_SESSION",\n', "");
    },
    "env_scrub",
  );
  expectFail(
    "dropped PluginListEntry field",
    (s) => {
      s["protocolTs"] = s["protocolTs"].replace("  min_herdr_version?: string;\n", "");
    },
    "min_herdr_version",
  );
  // Emptied conformance fixture must fail the integrity check.
  {
    const doctoredConf = JSON.stringify({ format: "hoxay/plugin-contract-conformance", version: 1, cases: [] });
    const failures = runChecks(spec, doctoredConf, sources);
    if (!failures.some((f) => f.includes("conformance"))) {
      console.error("self-test: empty conformance fixture produced no failure");
      bad++;
    }
  }

  if (bad > 0) return 1;
  console.log("self-test: all doctored inputs rejected");
  return 0;
}

if (import.meta.main) {
  process.exit(process.argv.includes("--self-test") ? selfTest() : run());
}
