import { describe, expect, test } from "bun:test";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  buildManifest,
  formatSha256Sums,
  MANIFEST_NAME,
  parseAssetName,
  SUMS_NAME,
} from "./manifest";
import { assetName, parsePlatform } from "./package";

describe("parseAssetName", () => {
  test("maps platform zips to os/arch", () => {
    expect(parseAssetName("hoxay-macos-arm64.zip")).toEqual({
      os: "macos",
      arch: "arm64",
    });
    expect(parseAssetName("hoxay-macos-x64.zip")).toEqual({
      os: "macos",
      arch: "x64",
    });
    expect(parseAssetName("hoxay-windows-x64.zip")).toEqual({
      os: "windows",
      arch: "x64",
    });
  });

  test("rejects non-asset files", () => {
    for (const f of [
      "hoxay-release-manifest.json",
      "hoxay-SHA256SUMS.txt",
      "hoxay-macos-arm64.zip.sha256",
      "hoxay-linux-x64.zip",
      "hoxay-macos.zip",
      "random.zip",
    ]) {
      expect(parseAssetName(f)).toBeNull();
    }
  });
});

describe("package asset naming", () => {
  test("assetName matches the manifest contract", () => {
    for (const p of ["macos-arm64", "macos-x64", "windows-x64"] as const) {
      expect(parseAssetName(assetName(p))).not.toBeNull();
    }
  });

  test("parsePlatform rejects unknown platforms", () => {
    expect(() => parsePlatform("linux-x64")).toThrow();
    expect(parsePlatform("macos-arm64")).toBe("macos-arm64");
  });
});

describe("manifest", () => {
  test("buildManifest carries the release identity contract", () => {
    const m = buildManifest({
      version: "0.10.4",
      tag: "v0.10.4",
      commit: "a".repeat(40),
      flavor: "cpui",
      publishedAt: "2026-12-24T00:00:00.000Z",
      assets: [
        {
          file: "hoxay-macos-arm64.zip",
          os: "macos",
          arch: "arm64",
          sha256: "b".repeat(64),
          bytes: 123,
        },
      ],
    });
    expect(m.schema).toBe(1);
    expect(m.product).toBe("hoxay");
    expect(m.flavor).toBe("cpui");
    expect(m.version).toBe("0.10.4");
    expect(m.tag).toBe("v0.10.4");
    expect(m.commit).toBe("a".repeat(40));
    expect(m.assets).toHaveLength(1);
  });

  test("formatSha256Sums emits coreutils format", () => {
    const sums = formatSha256Sums([
      { file: "hoxay-macos-arm64.zip", sha256: "c".repeat(64) },
      { file: "hoxay-windows-x64.zip", sha256: "d".repeat(64) },
    ]);
    expect(sums).toBe(
      `${"c".repeat(64)}  hoxay-macos-arm64.zip\n` +
        `${"d".repeat(64)}  hoxay-windows-x64.zip\n`,
    );
  });

  test("manifest file names are stable contract constants", () => {
    expect(MANIFEST_NAME).toBe("hoxay-release-manifest.json");
    expect(SUMS_NAME).toBe("hoxay-SHA256SUMS.txt");
  });

  test("end-to-end: assets dir -> manifest + sums", async () => {
    const { execFileSync } = await import("node:child_process");
    const dir = mkdtempSync(join(tmpdir(), "hoxay-release-test-"));
    writeFileSync(join(dir, "hoxay-macos-arm64.zip"), "fake-zip-bytes");
    writeFileSync(join(dir, "hoxay-windows-x64.zip"), "other-bytes");
    writeFileSync(join(dir, "unrelated.txt"), "ignore me");
    const commit = "e".repeat(40);
    execFileSync(
      "bun",
      [
        join(import.meta.dir, "manifest.ts"),
        "--dir",
        dir,
        "--version",
        "0.10.4",
        "--tag",
        "v0.10.4",
        "--commit",
        commit,
        "--flavor",
        "cpui",
      ],
      { stdio: "pipe" },
    );
    const manifest = JSON.parse(
      readFileSync(join(dir, MANIFEST_NAME), "utf8"),
    ) as { assets: { file: string; sha256: string }[] };
    expect(manifest.assets.map((a) => a.file)).toEqual([
      "hoxay-macos-arm64.zip",
      "hoxay-windows-x64.zip",
    ]);
    for (const a of manifest.assets) {
      expect(a.sha256).toMatch(/^[0-9a-f]{64}$/);
    }
    const sums = readFileSync(join(dir, SUMS_NAME), "utf8");
    expect(sums).toContain("hoxay-macos-arm64.zip");
    expect(sums).not.toContain("unrelated.txt");
  });
});
