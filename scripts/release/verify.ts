#!/usr/bin/env bun
/**
 * Verifies release artifact identity before publish
 * (rebuildup/hoxay#1683 — audit finding on the v0.10.4-rc.3 install
 * evidence: `CFBundleShortVersionString 0.10.3` vs manifest `v0.10.4`).
 *
 * Version policy (docs/development.md "Release version policy"):
 * a tag `vX.Y.Z[-prerelease]` produces
 *   manifest.version = X.Y.Z[-prerelease]   (tag minus the leading `v`)
 *   product version = X.Y.Z                  (embedded in every binary,
 *                                             plist and VERSION.txt;
 *                                             prerelease suffix lives
 *                                             only in tag/manifest)
 * `package.json` must therefore carry the product version X.Y.Z.
 *
 * Two modes, both fail-closed (any mismatch throws):
 *
 *   # per-platform job, after package.ts — checks the unpacked payload
 *   # and the real executable's `--version` identity JSON:
 *   bun scripts/release/verify.ts --platform macos-arm64 \
 *     --dist release-dist.noindex --version 0.10.4 --commit <sha>
 *
 *   # publish job, after manifest.ts — checks manifest/tag/commit,
 *   # asset set, sha256/bytes and the embedded version inside every
 *   # zip, before any upload happens:
 *   bun scripts/release/verify.ts --dir release-assets \
 *     --tag v0.10.4 --commit <sha>
 */
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import {
  MANIFEST_NAME,
  parseAssetName,
  sha256File,
  SUMS_NAME,
  type ReleaseManifest,
} from "./manifest";
import type { Platform } from "./package";

const ROOT = join(import.meta.dir, "../..");
const PACKAGE_JSON = join(ROOT, "package.json");

const TAG_RE = /^v(\d+\.\d+\.\d+)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$/;

export interface ReleaseIdentity {
  tag: string;
  /** `manifest.version` — the tag minus the leading `v`. */
  manifestVersion: string;
  /** Product version embedded in binaries/plists — `X.Y.Z` only. */
  productVersion: string;
}

/** Derive manifest/product versions from a release tag; throws on bad tags. */
export function releaseIdentity(tag: string): ReleaseIdentity {
  const m = tag.match(TAG_RE);
  if (!m) {
    throw new Error(
      `release tag must look like vX.Y.Z[-prerelease], got "${tag}"`,
    );
  }
  return {
    tag,
    manifestVersion: `${m[1]}${m[2] ?? ""}`,
    productVersion: m[1],
  };
}

/** `CFBundleShortVersionString` out of Info.plist XML text. */
export function plistShortVersion(plist: string): string | null {
  const m = plist.match(
    /<key>CFBundleShortVersionString<\/key>\s*<string>([^<]+)<\/string>/,
  );
  return m ? m[1] : null;
}

/** `CFBundleVersion` out of Info.plist XML text. */
export function plistBundleVersion(plist: string): string | null {
  const m = plist.match(
    /<key>CFBundleVersion<\/key>\s*<string>([^<]+)<\/string>/,
  );
  return m ? m[1] : null;
}

/** First line of a VERSION.txt payload. */
export function versionFileVersion(text: string): string | null {
  const line = text.split("\n", 1)[0]?.trim();
  return line ? line : null;
}

/** Zip entry reader — `unzip -p` (ubuntu/macos runners, local dev). */
export function zipEntry(zipPath: string, entry: string): string {
  return execFileSync("unzip", ["-p", zipPath, entry], {
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
    stdio: ["ignore", "pipe", "pipe"],
  });
}

/** Payload paths relative to the dist root / zip root (identical). */
function payloadPaths(platform: Platform): { versionFile: string; exe: string } {
  if (platform.startsWith("macos")) {
    return {
      versionFile: "hoxay.app/Contents/Info.plist",
      exe: "hoxay.app/Contents/MacOS/hoxay",
    };
  }
  return {
    versionFile: "hoxay-windows-x64/VERSION.txt",
    exe: "hoxay-windows-x64/hoxay.exe",
  };
}

/** True when this host can execute the target platform's binary. */
export function hostRuns(platform: Platform): boolean {
  if (platform.startsWith("macos")) {
    const arch = platform === "macos-arm64" ? "arm64" : "x64";
    return process.platform === "darwin" && process.arch === arch;
  }
  return process.platform === "win32" && process.arch === "x64";
}

interface EmbeddedVersion {
  short: string | null;
  bundle: string | null;
}

/** Embedded product version from plist text or VERSION.txt text. */
export function embeddedVersion(
  platform: Platform,
  text: string,
): EmbeddedVersion {
  if (platform.startsWith("macos")) {
    return { short: plistShortVersion(text), bundle: plistBundleVersion(text) };
  }
  return { short: versionFileVersion(text), bundle: null };
}

function check(cond: boolean, label: string, failures: string[]) {
  if (!cond) failures.push(label);
}

// ---------------------------------------------------------------------------
// Mode A: per-platform artifact check (unpacked payload + exe --version)
// ---------------------------------------------------------------------------

export interface ArtifactCheckArgs {
  platform: Platform;
  /** release-dist.noindex — holds hoxay.app / hoxay-windows-x64 + zips. */
  dist: string;
  /** Expected product version X.Y.Z. */
  version: string;
  /** Expected full commit SHA stamped into the binary. */
  commit: string;
  packageJsonPath?: string;
  /** Override exe execution (tests); default runs when hostRuns(). */
  runExe?: boolean;
}

export function verifyArtifact(args: ArtifactCheckArgs): string[] {
  const failures: string[] = [];
  const pkgPath = args.packageJsonPath ?? PACKAGE_JSON;
  const pkg = JSON.parse(readFileSync(pkgPath, "utf8")) as {
    version?: string;
  };

  check(
    pkg.version === args.version,
    `package.json version ${pkg.version ?? "?"} != expected ${args.version}`,
    failures,
  );

  const paths = payloadPaths(args.platform);
  const versionFile = join(args.dist, paths.versionFile);
  check(existsSync(versionFile), `missing payload version file ${versionFile}`, failures);
  if (existsSync(versionFile)) {
    const embedded = embeddedVersion(
      args.platform,
      readFileSync(versionFile, "utf8"),
    );
    check(
      embedded.short === args.version,
      `embedded version ${embedded.short ?? "?"} != expected ${args.version} (${versionFile})`,
      failures,
    );
    if (embedded.bundle !== null) {
      check(
        embedded.bundle.startsWith(`${args.version}.`),
        `CFBundleVersion ${embedded.bundle} does not start with ${args.version}.`,
        failures,
      );
    }
  }

  const exePath = join(args.dist, paths.exe);
  const shouldRun = args.runExe ?? hostRuns(args.platform);
  if (shouldRun) {
    check(existsSync(exePath), `missing executable ${exePath}`, failures);
    if (existsSync(exePath)) {
      let ident: { version?: string; commit?: string } | null = null;
      try {
        const out = execFileSync(exePath, ["--version"], {
          encoding: "utf8",
          timeout: 30_000,
          stdio: ["ignore", "pipe", "pipe"],
        });
        ident = JSON.parse(out) as { version?: string; commit?: string };
      } catch (e) {
        failures.push(`exe --version failed: ${e instanceof Error ? e.message : e}`);
      }
      if (ident) {
        check(
          ident.version === args.version,
          `exe --version reports ${ident.version ?? "?"} != ${args.version}`,
          failures,
        );
        check(
          ident.commit === args.commit,
          `exe --version commit ${ident.commit ?? "?"} != ${args.commit}`,
          failures,
        );
      }
    }
  } else {
    console.log(
      `verify: skipping exe --version for ${args.platform} (host cannot run it); publish-mode zip check still enforces embedded version`,
    );
  }

  return failures;
}

// ---------------------------------------------------------------------------
// Mode B: publish-side manifest + asset verification
// ---------------------------------------------------------------------------

export interface ManifestCheckArgs {
  dir: string;
  tag: string;
  commit: string;
  /** Zip entry reader — injectable for tests. */
  readEntry?: (zipPath: string, entry: string) => string;
}

function sumsEntries(path: string): Map<string, string> {
  const map = new Map<string, string>();
  for (const line of readFileSync(path, "utf8").split("\n")) {
    const m = line.match(/^([0-9a-f]{64})  (\S+)\s*$/);
    if (m) map.set(m[2], m[1]);
  }
  return map;
}

export function verifyReleaseDir(args: ManifestCheckArgs): string[] {
  const failures: string[] = [];
  const readEntry = args.readEntry ?? zipEntry;
  const identity = releaseIdentity(args.tag);

  const manifestPath = join(args.dir, MANIFEST_NAME);
  check(existsSync(manifestPath), `missing ${MANIFEST_NAME}`, failures);
  if (!existsSync(manifestPath)) return failures;

  let manifest: ReleaseManifest;
  try {
    manifest = JSON.parse(readFileSync(manifestPath, "utf8")) as ReleaseManifest;
  } catch (e) {
    failures.push(`manifest is not valid JSON: ${e instanceof Error ? e.message : e}`);
    return failures;
  }

  check(manifest.schema === 1, `manifest schema ${manifest.schema} != 1`, failures);
  check(manifest.product === "hoxay", `manifest product ${manifest.product} != hoxay`, failures);
  check(
    manifest.tag === args.tag,
    `manifest.tag ${manifest.tag} != ${args.tag}`,
    failures,
  );
  check(
    manifest.version === identity.manifestVersion,
    `manifest.version ${manifest.version} != ${identity.manifestVersion} (from tag ${args.tag})`,
    failures,
  );
  check(
    manifest.commit === args.commit,
    `manifest.commit ${manifest.commit} != ${args.commit}`,
    failures,
  );

  // Asset set: every hoxay-*.zip present must be declared and vice versa.
  const onDisk = readdirSync(args.dir)
    .filter((f) => parseAssetName(f) !== null && statSync(join(args.dir, f)).isFile())
    .sort();
  const declared = (manifest.assets ?? []).map((a) => a.file).sort();
  check(
    JSON.stringify(onDisk) === JSON.stringify(declared),
    `asset set mismatch: disk=${onDisk.join(",")} manifest=${declared.join(",")}`,
    failures,
  );

  for (const asset of manifest.assets ?? []) {
    const parsed = parseAssetName(asset.file);
    check(parsed !== null, `manifest asset ${asset.file} is not a platform zip`, failures);
    if (parsed) {
      check(
        asset.os === parsed.os && asset.arch === parsed.arch,
        `manifest asset ${asset.file} os/arch ${asset.os}/${asset.arch} != filename ${parsed.os}/${parsed.arch}`,
        failures,
      );
    }
    const path = join(args.dir, asset.file);
    check(existsSync(path), `missing asset file ${asset.file}`, failures);
    if (existsSync(path)) {
      const digest = sha256File(path);
      check(
        digest === asset.sha256,
        `sha256 mismatch for ${asset.file}: file=${digest} manifest=${asset.sha256}`,
        failures,
      );
      const size = statSync(path).size;
      check(
        size === asset.bytes,
        `size mismatch for ${asset.file}: file=${size} manifest=${asset.bytes}`,
        failures,
      );
      // Embedded product version inside the zip — the publish gate that
      // would have caught the 0.10.3 plist on rc.3.
      if (parsed) {
        const platform: Platform =
          parsed.os === "windows" ? "windows-x64" : `macos-${parsed.arch}`;
        const entry = payloadPaths(platform).versionFile;
        try {
          const embedded = embeddedVersion(platform, readEntry(path, entry));
          check(
            embedded.short === identity.productVersion,
            `embedded version in ${asset.file} is ${embedded.short ?? "?"} != ${identity.productVersion}`,
            failures,
          );
        } catch (e) {
          failures.push(
            `cannot read ${entry} from ${asset.file}: ${e instanceof Error ? e.message : e}`,
          );
        }
      }
    }
  }

  // SHA256SUMS must agree with the manifest assets.
  const sumsPath = join(args.dir, SUMS_NAME);
  check(existsSync(sumsPath), `missing ${SUMS_NAME}`, failures);
  if (existsSync(sumsPath)) {
    const sums = sumsEntries(sumsPath);
    for (const a of manifest.assets ?? []) {
      check(
        sums.get(a.file) === a.sha256,
        `${SUMS_NAME} entry for ${a.file} != manifest sha256`,
        failures,
      );
    }
    check(
      sums.size === (manifest.assets ?? []).length,
      `${SUMS_NAME} lists ${sums.size} files but manifest declares ${(manifest.assets ?? []).length}`,
      failures,
    );
  }

  return failures;
}

// ---------------------------------------------------------------------------

function argValue(flag: string): string {
  const i = process.argv.indexOf(flag);
  if (i < 0 || i + 1 >= process.argv.length) {
    throw new Error(`missing ${flag}`);
  }
  return process.argv[i + 1];
}

function argFlag(flag: string): boolean {
  return process.argv.includes(flag);
}

function main() {
  if (argFlag("--platform")) {
    const platform = argValue("--platform") as Platform;
    const failures = verifyArtifact({
      platform,
      dist: argValue("--dist"),
      version: argValue("--version"),
      commit: argValue("--commit"),
    });
    if (failures.length > 0) {
      for (const f of failures) console.error(`verify FAILED: ${f}`);
      process.exit(1);
    }
    console.log(`verify: ${platform} artifact identity OK`);
    return;
  }
  if (argFlag("--dir")) {
    const failures = verifyReleaseDir({
      dir: argValue("--dir"),
      tag: argValue("--tag"),
      commit: argValue("--commit"),
    });
    if (failures.length > 0) {
      for (const f of failures) console.error(`verify FAILED: ${f}`);
      process.exit(1);
    }
    console.log(`verify: release manifest + assets OK for ${argValue("--tag")}`);
    return;
  }
  throw new Error(
    "usage: verify.ts --platform <p> --dist <dir> --version <X.Y.Z> --commit <sha> | --dir <dir> --tag <vX.Y.Z> --commit <sha>",
  );
}

if (import.meta.main) {
  main();
}
