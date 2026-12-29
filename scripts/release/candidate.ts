#!/usr/bin/env bun
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { parsePlatform } from "./package";
import { hostRuns } from "./verify";

const root = join(import.meta.dir, "../..");

export function candidateCommands(
  env: NodeJS.ProcessEnv,
  commit: string,
  version: string,
  canRun = hostRuns,
): string[][] {
  if (!commit || env.REL_COMMIT !== commit) throw new Error("REL_COMMIT must match HEAD");
  if (!version || env.PRODUCT_VERSION !== version) throw new Error("PRODUCT_VERSION must match package.json");
  for (const key of ["HOXAY_VERSION", "HOXAY_COMMIT", "HERDR_T3_COMMIT", "HOXAY_BUILD_TAG", "HERDR_T3_BUILD_TAG"]) {
    if (env[key]) throw new Error(`Candidate identity override: ${key}`);
  }
  const platform = parsePlatform(env.PLATFORM);
  if (!canRun(platform)) throw new Error(`Host cannot execute ${platform}`);
  return [
    ["scripts/build/native.ts", "--ui", "cpui", "--release"],
    ["scripts/release/package.ts", "--platform", platform],
    ["scripts/release/verify.ts", "--platform", platform, "--dist", "release-dist.noindex",
      "--version", version, "--commit", commit],
  ];
}

if (import.meta.main) {
  const commit = execFileSync("git", ["rev-parse", "HEAD"], { cwd: root, encoding: "utf8" }).trim();
  const { version } = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
  const commands = candidateCommands(process.env, commit, version);
  execFileSync("git", ["diff", "--exit-code", "--quiet", "HEAD", "--"], { cwd: root });
  for (const args of commands) {
    execFileSync(process.execPath, args, { cwd: root, stdio: "inherit" });
  }
}
