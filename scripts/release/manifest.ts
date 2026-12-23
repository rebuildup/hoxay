#!/usr/bin/env bun
/**
 * Aggregates packaged release assets into the published manifest and
 * checksum file (rebuildup/hoxay#1665).
 *
 * Runs in the release workflow's publish job over the directory that
 * holds the downloaded `hoxay-<platform>.zip` files:
 *
 *   bun scripts/release/manifest.ts \
 *     --dir release-assets \
 *     --version 0.10.4 --tag v0.10.4 --commit <full-sha> --flavor cpui
 *
 * Writes `hoxay-release-manifest.json` and `hoxay-SHA256SUMS.txt`
 * into the same directory. The manifest is the machine-readable
 * contract the GUI updater (#1667) and lifecycle scripts (#1666)
 * consume; the sums file is the human/verifier-facing checksum list.
 */
import { createHash } from "node:crypto";
import { readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const MANIFEST_SCHEMA = 1;
export const MANIFEST_NAME = "hoxay-release-manifest.json";
export const SUMS_NAME = "hoxay-SHA256SUMS.txt";

export interface ReleaseAsset {
  file: string;
  os: "macos" | "windows";
  arch: "arm64" | "x64";
  sha256: string;
  bytes: number;
}

export interface ReleaseManifest {
  schema: number;
  product: "hoxay";
  flavor: string;
  version: string;
  tag: string;
  commit: string;
  published_at: string;
  assets: ReleaseAsset[];
}

const ASSET_RE = /^hoxay-(macos-(?:arm64|x64)|windows-x64)\.zip$/;

/** Parse `hoxay-<platform>.zip` into os/arch; null for non-assets. */
export function parseAssetName(file: string): { os: ReleaseAsset["os"]; arch: ReleaseAsset["arch"] } | null {
  const m = file.match(ASSET_RE);
  if (!m) return null;
  const platform = m[1];
  if (platform === "windows-x64") return { os: "windows", arch: "x64" };
  return {
    os: "macos",
    arch: platform === "macos-arm64" ? "arm64" : "x64",
  };
}

export function sha256File(path: string): string {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

export function formatSha256Sums(assets: { file: string; sha256: string }[]): string {
  return assets.map((a) => `${a.sha256}  ${a.file}\n`).join("");
}

export function buildManifest(args: {
  version: string;
  tag: string;
  commit: string;
  flavor: string;
  publishedAt: string;
  assets: ReleaseAsset[];
}): ReleaseManifest {
  return {
    schema: MANIFEST_SCHEMA,
    product: "hoxay",
    flavor: args.flavor,
    version: args.version,
    tag: args.tag,
    commit: args.commit,
    published_at: args.publishedAt,
    assets: args.assets,
  };
}

function argValue(flag: string): string {
  const i = process.argv.indexOf(flag);
  if (i < 0 || i + 1 >= process.argv.length) {
    throw new Error(`missing ${flag}`);
  }
  return process.argv[i + 1];
}

function main() {
  const dir = argValue("--dir");
  const version = argValue("--version");
  const tag = argValue("--tag");
  const commit = argValue("--commit");
  const flavor = argValue("--flavor");
  if (!/^[0-9a-f]{40}$/.test(commit)) {
    throw new Error(`--commit must be a full 40-char SHA, got "${commit}"`);
  }

  const assets: ReleaseAsset[] = [];
  for (const file of readdirSync(dir).sort()) {
    const parsed = parseAssetName(file);
    if (!parsed) continue;
    const path = join(dir, file);
    if (!statSync(path).isFile()) continue;
    assets.push({
      file,
      os: parsed.os,
      arch: parsed.arch,
      sha256: sha256File(path),
      bytes: statSync(path).size,
    });
  }
  if (assets.length === 0) {
    throw new Error(`no hoxay-*.zip assets found in ${dir}`);
  }

  const manifest = buildManifest({
    version,
    tag,
    commit,
    flavor,
    publishedAt: new Date().toISOString(),
    assets,
  });
  writeFileSync(join(dir, MANIFEST_NAME), `${JSON.stringify(manifest, null, 2)}\n`);
  writeFileSync(join(dir, SUMS_NAME), formatSha256Sums(assets));
  console.log(`manifest: ${assets.length} asset(s) -> ${dir}`);
}

if (import.meta.main) {
  main();
}
