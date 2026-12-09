#!/usr/bin/env bun
/**
 * Record exploratory findings into the evidence of the current git SHA.
 *
 * Usage:
 *   bun quality/terminal-parity/explore/record.ts <findings.json> [--out PATH]
 *
 * The input file is a list of findings (the schema of
 * `../lib/catalog/findings.ts`). Existing findings for the same
 * id are replaced — the file is the current state of the review, not a
 * diary — and the merged result is written next to the run report.
 */
import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { emptyFindings, findingsPath, mergeFindings, type Finding } from "../lib/catalog/findings.ts";

function gitSha(): string {
  return execFileSync("git", ["rev-parse", "HEAD"], { encoding: "utf8" }).trim();
}

const [input, ...rest] = process.argv.slice(2);
if (!input) {
  console.error("usage: record.ts <findings.json> [--out PATH]");
  process.exit(2);
}
const outIndex = rest.indexOf("--out");
const out = outIndex >= 0 ? (rest[outIndex + 1] ?? "") : "";

const sha = gitSha();
const incoming = JSON.parse(readFileSync(input, "utf8")) as Finding[];
const path = out || findingsPath(sha);
mkdirSync(dirname(path), { recursive: true });

let base = emptyFindings(sha);
try {
  const previous = JSON.parse(readFileSync(path, "utf8")) as typeof base;
  if (Array.isArray(previous.findings)) base = previous;
} catch {
  /* no previous findings — start fresh */
}

const merged = mergeFindings(base, incoming, sha);
writeFileSync(path, `${JSON.stringify(merged, null, 2)}\n`);
console.log(`findings: ${path} (${merged.findings.length})`);
