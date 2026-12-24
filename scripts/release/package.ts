#!/usr/bin/env bun
/**
 * Packages the CPUI native bundle into a distributable release asset
 * (rebuildup/hoxay#1665).
 *
 * Runs on the release workflow's per-platform job after
 * `bun scripts/build/native.ts --ui cpui --release` produced
 * `native-dist.noindex/`. The output is normalized to the *product*
 * name — `hoxay.app` / `hoxay.exe`, never `hoxay-cpui` — mirroring the
 * rename `pc-setup`'s `stage_app` performs at install time, so the
 * published artifact is what a user actually runs
 * (rebuildup/hoxay#1117 product-name decision).
 *
 *   bun scripts/release/package.ts --platform macos-arm64
 *   bun scripts/release/package.ts --platform macos-x64
 *   bun scripts/release/package.ts --platform windows-x64
 *
 * Output under `release-dist.noindex/` (gitignored):
 *   hoxay-<platform>.zip
 *   hoxay-<platform>.zip.sha256
 */
import { execFileSync } from "node:child_process";
import {
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createHash } from "node:crypto";
import { join } from "node:path";

const ROOT = join(import.meta.dir, "../..");
const DIST = join(ROOT, "native-dist.noindex");
const OUT = join(ROOT, "release-dist.noindex");

export type Platform = "macos-arm64" | "macos-x64" | "windows-x64";

export function parsePlatform(arg: string | undefined): Platform {
  if (
    arg === "macos-arm64" ||
    arg === "macos-x64" ||
    arg === "windows-x64"
  ) {
    return arg;
  }
  throw new Error(
    `--platform must be macos-arm64, macos-x64 or windows-x64, got "${arg ?? ""}"`,
  );
}

/** Asset file name for a platform — the contract #1666/#1667 consume. */
export function assetName(platform: Platform): string {
  return `hoxay-${platform}.zip`;
}

function sha256File(path: string): string {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

/** Normalize `hoxay-cpui.app` into product-named `hoxay.app` (macOS). */
function normalizeMacApp(src: string, dst: string) {
  // ditto preserves bundle metadata/symlinks the way the managed
  // install's stage_app copy does.
  execFileSync("ditto", [src, dst]);
  const macos = join(dst, "Contents", "MacOS");
  const exeSrc = join(macos, "hoxay-cpui");
  const exeDst = join(macos, "hoxay");
  if (!existsSync(exeSrc)) {
    throw new Error(`missing cpui executable: ${exeSrc}`);
  }
  renameSync(exeSrc, exeDst);
  const plist = join(dst, "Contents", "Info.plist");
  execFileSync("/usr/libexec/PlistBuddy", [
    "-c",
    "Set CFBundleExecutable hoxay",
    "-c",
    "Set CFBundleName hoxay",
    "-c",
    "Set CFBundleDisplayName hoxay",
    plist,
  ]);
  // Same ad-hoc re-sign pc-setup's stage_app performs for the cpui
  // flavor; the .cpui bundle id is kept (upgrade identity).
  execFileSync("codesign", ["--force", "--deep", "--sign", "-", dst], {
    stdio: "inherit",
  });
}

/** Normalize the CPUI Windows bundle dir to product exe name. */
function normalizeWindowsDir(src: string, dst: string) {
  cpSync(src, dst, { recursive: true });
  const exeSrc = join(dst, "hoxay-cpui.exe");
  const exeDst = join(dst, "hoxay.exe");
  if (!existsSync(exeSrc)) {
    throw new Error(`missing cpui executable: ${exeSrc}`);
  }
  renameSync(exeSrc, exeDst);
}

function main() {
  const pi = process.argv.indexOf("--platform");
  const platform = parsePlatform(pi >= 0 ? process.argv[pi + 1] : undefined);
  rmSync(OUT, { recursive: true, force: true });
  mkdirSync(OUT, { recursive: true });

  const asset = assetName(platform);
  const zipPath = join(OUT, asset);

  if (platform.startsWith("macos")) {
    const src = join(DIST, "hoxay-cpui.app");
    if (!existsSync(src)) {
      throw new Error(`missing bundle: ${src} (run native.ts --ui cpui --release first)`);
    }
    const normalized = join(OUT, "hoxay.app");
    normalizeMacApp(src, normalized);
    // ditto preserves bundle metadata/resource forks the way the
    // managed install's stage_app copy does.
    execFileSync("ditto", [
      "-c",
      "-k",
      "--keepParent",
      normalized,
      zipPath,
    ]);
  } else {
    const src = join(DIST, "hoxay-cpui-windows-x64");
    if (!existsSync(src)) {
      throw new Error(
        `missing bundle: ${src} (run native.ts --ui cpui --release first)`,
      );
    }
    const normalized = join(OUT, "hoxay-windows-x64");
    normalizeWindowsDir(src, normalized);
    // `tar -a` is not portable: macOS bsdtar maps the .zip suffix to its
    // zip writer, but the tar resolved on windows-latest (Git Bash)
    // treats .zip as no compression and emits a POSIX tar — v0.10.4-rc.3
    // shipped exactly that (rebuildup/hoxay#1686). Compress-Archive
    // writes backslash-separated entry names (`dir\file`) which are not
    // APPNOTE zip paths — `unzip`/verify.ts could not read them
    // (rebuildup/hoxay#1686 follow-up). System.IO.Compression writes
    // canonical forward-slash entries with the hoxay-windows-x64/
    // top-level dir preserved, matching the macOS zip layout.
    const ps = [
      "Add-Type -AssemblyName System.IO.Compression.FileSystem",
      `$src = '${normalized.replace(/'/g, "''")}'`,
      `$dst = '${zipPath.replace(/'/g, "''")}'`,
      "if (Test-Path -LiteralPath $dst) { Remove-Item -LiteralPath $dst -Force }",
      "$zip = [System.IO.Compression.ZipFile]::Open($dst, 'Create')",
      "try {",
      "  $root = (Resolve-Path -LiteralPath $src).Path",
      "  $prefix = Split-Path $root -Leaf",
      "  Get-ChildItem -LiteralPath $root -Recurse -File | ForEach-Object {",
      "    $rel = $_.FullName.Substring($root.Length).TrimStart('\\','/') -replace '\\\\','/'",
      "    [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $_.FullName, \"$prefix/$rel\") | Out-Null",
      "  }",
      "} finally { $zip.Dispose() }",
    ].join("; ");
    execFileSync(
      "powershell",
      ["-NoProfile", "-NonInteractive", "-Command", ps],
      { stdio: "inherit" },
    );
  }

  const digest = sha256File(zipPath);
  writeFileSync(`${zipPath}.sha256`, `${digest}  ${asset}\n`);
  console.log(`release asset: ${zipPath}`);
  console.log(`sha256: ${digest}`);
}

if (import.meta.main) {
  main();
}
