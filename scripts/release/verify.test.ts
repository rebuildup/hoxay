import { describe, expect, test } from "bun:test";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  buildManifest,
  formatSha256Sums,
  MANIFEST_NAME,
  sha256File,
  SUMS_NAME,
} from "./manifest";
import {
  embeddedVersion,
  plistBundleVersion,
  plistShortVersion,
  releaseIdentity,
  verifyArtifact,
  verifyReleaseDir,
  versionFileVersion,
} from "./verify";

const COMMIT = "caafab30a".padEnd(40, "0");

function plistXml(short: string, bundle: string): string {
  return `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
\t<key>CFBundleShortVersionString</key><string>${short}</string>
\t<key>CFBundleVersion</key><string>${bundle}</string>
</dict>
</plist>
`;
}

const PLIST_0104 = plistXml("0.10.4", "0.10.4.caafab30");
const PLIST_0103 = plistXml("0.10.3", "0.10.3.caafab30");

describe("releaseIdentity", () => {
  test("stable tag: manifest and product versions are identical", () => {
    expect(releaseIdentity("v0.10.4")).toEqual({
      tag: "v0.10.4",
      manifestVersion: "0.10.4",
      productVersion: "0.10.4",
    });
  });

  test("rc tag: prerelease suffix stays in manifest.version only", () => {
    expect(releaseIdentity("v0.10.4-rc.3")).toEqual({
      tag: "v0.10.4-rc.3",
      manifestVersion: "0.10.4-rc.3",
      productVersion: "0.10.4",
    });
  });

  test("rejects non-release tags", () => {
    for (const t of ["0.10.4", "v0.10", "latest", "v0.10.4-", "release"]) {
      expect(() => releaseIdentity(t)).toThrow();
    }
  });
});

describe("embedded version extraction", () => {
  test("plist keys", () => {
    expect(plistShortVersion(PLIST_0104)).toBe("0.10.4");
    expect(plistBundleVersion(PLIST_0104)).toBe("0.10.4.caafab30");
    expect(plistShortVersion("no plist")).toBeNull();
  });

  test("VERSION.txt first line", () => {
    expect(versionFileVersion("0.10.4\nwindows-x64\nrelease\n")).toBe("0.10.4");
    expect(versionFileVersion("\n0.10.4\n")).toBeNull();
  });

  test("embeddedVersion dispatches on platform", () => {
    expect(embeddedVersion("macos-arm64", PLIST_0104).short).toBe("0.10.4");
    expect(embeddedVersion("windows-x64", "0.10.4\nwindows-x64\n").short).toBe(
      "0.10.4",
    );
  });
});

describe("verifyArtifact", () => {
  function makeDist(
    platform: "macos-arm64" | "windows-x64",
    versionFileBody: string,
  ) {
    const dist = mkdtempSync(join(tmpdir(), "verify-dist-"));
    const pkgDir = mkdtempSync(join(tmpdir(), "verify-pkg-"));
    writeFileSync(
      join(pkgDir, "package.json"),
      JSON.stringify({ version: "0.10.4" }),
    );
    if (platform === "macos-arm64") {
      const dir = join(dist, "hoxay.app", "Contents");
      mkdirSync(dir, { recursive: true });
      writeFileSync(join(dir, "Info.plist"), versionFileBody);
    } else {
      const dir = join(dist, "hoxay-windows-x64");
      mkdirSync(dir, { recursive: true });
      writeFileSync(join(dir, "VERSION.txt"), versionFileBody);
    }
    return { dist, packageJsonPath: join(pkgDir, "package.json") };
  }

  test("passes for a consistent macOS payload", () => {
    const { dist, packageJsonPath } = makeDist("macos-arm64", PLIST_0104);
    expect(
      verifyArtifact({
        platform: "macos-arm64",
        dist,
        version: "0.10.4",
        commit: COMMIT,
        packageJsonPath,
        runExe: false,
      }),
    ).toEqual([]);
  });

  test("fails on the rc.3 regression: plist 0.10.3 vs expected 0.10.4", () => {
    const { dist, packageJsonPath } = makeDist("macos-arm64", PLIST_0103);
    const failures = verifyArtifact({
      platform: "macos-arm64",
      dist,
      version: "0.10.4",
      commit: COMMIT,
      packageJsonPath,
      runExe: false,
    });
    expect(failures.some((f) => f.includes("embedded version 0.10.3"))).toBe(true);
  });

  test("fails when package.json was never bumped", () => {
    const { dist, packageJsonPath } = makeDist("macos-arm64", PLIST_0104);
    writeFileSync(packageJsonPath, JSON.stringify({ version: "0.10.3" }));
    const failures = verifyArtifact({
      platform: "macos-arm64",
      dist,
      version: "0.10.4",
      commit: COMMIT,
      packageJsonPath,
      runExe: false,
    });
    expect(failures.some((f) => f.includes("package.json version 0.10.3"))).toBe(
      true,
    );
  });

  test("windows payload checks VERSION.txt", () => {
    const { dist, packageJsonPath } = makeDist(
      "windows-x64",
      "0.10.3\nwindows-x64\nrelease\n",
    );
    const failures = verifyArtifact({
      platform: "windows-x64",
      dist,
      version: "0.10.4",
      commit: COMMIT,
      packageJsonPath,
      runExe: false,
    });
    expect(failures.some((f) => f.includes("embedded version 0.10.3"))).toBe(true);
  });
});

function fixtureReleaseDir(opts: {
  tag?: string;
  commit?: string;
  tamper?: (dir: string, manifest: ReturnType<typeof buildManifest>) => void;
  assets?: string[];
  embedded?: Record<string, string>;
}) {
  const dir = mkdtempSync(join(tmpdir(), "verify-rel-"));
  const tag = opts.tag ?? "v0.10.4-rc.3";
  const commit = opts.commit ?? COMMIT;
  const files = opts.assets ?? [
    "hoxay-macos-arm64.zip",
    "hoxay-macos-x64.zip",
    "hoxay-windows-x64.zip",
  ];
  const assets = files.map((file) => {
    writeFileSync(join(dir, file), `payload:${file}`);
    const parsed = file.includes("windows")
      ? { os: "windows" as const, arch: "x64" as const }
      : {
          os: "macos" as const,
          arch: file.includes("arm64") ? ("arm64" as const) : ("x64" as const),
        };
    return {
      file,
      os: parsed.os,
      arch: parsed.arch,
      sha256: sha256File(join(dir, file)),
      bytes: Buffer.byteLength(`payload:${file}`),
    };
  });
  const manifest = buildManifest({
    version: tag.slice(1),
    tag,
    commit,
    flavor: "cpui",
    publishedAt: new Date().toISOString(),
    assets,
  });
  writeFileSync(join(dir, MANIFEST_NAME), JSON.stringify(manifest, null, 2));
  writeFileSync(join(dir, SUMS_NAME), formatSha256Sums(assets));
  opts.tamper?.(dir, manifest);

  const embedded = opts.embedded ?? {
    "hoxay.app/Contents/Info.plist": PLIST_0104,
    "hoxay-windows-x64/VERSION.txt": "0.10.4\nwindows-x64\nrelease\n",
  };
  return {
    dir,
    readEntry: (zipPath: string, entry: string) => {
      const key = entry;
      const text = embedded[key];
      if (text === undefined) throw new Error(`no such entry ${entry} in ${zipPath}`);
      return text;
    },
  };
}

describe("verifyReleaseDir", () => {
  test("passes for a consistent rc release dir", () => {
    const { dir, readEntry } = fixtureReleaseDir({});
    expect(
      verifyReleaseDir({ dir, tag: "v0.10.4-rc.3", commit: COMMIT, readEntry }),
    ).toEqual([]);
  });

  test("passes for a stable tag too", () => {
    const { dir, readEntry } = fixtureReleaseDir({ tag: "v0.10.4" });
    expect(
      verifyReleaseDir({ dir, tag: "v0.10.4", commit: COMMIT, readEntry }),
    ).toEqual([]);
  });

  test("fails on tampered manifest.version (the rc.3 class of bug)", () => {
    const { dir, readEntry } = fixtureReleaseDir({
      tamper: (d, m) => {
        m.version = "0.10.4"; // dropped the -rc.3 suffix
        writeFileSync(join(d, MANIFEST_NAME), JSON.stringify(m, null, 2));
      },
    });
    const failures = verifyReleaseDir({
      dir,
      tag: "v0.10.4-rc.3",
      commit: COMMIT,
      readEntry,
    });
    expect(failures.some((f) => f.includes("manifest.version"))).toBe(true);
  });

  test("fails on embedded 0.10.3 plist inside the zip", () => {
    const { dir, readEntry } = fixtureReleaseDir({
      embedded: { "hoxay.app/Contents/Info.plist": PLIST_0103 },
    });
    const failures = verifyReleaseDir({
      dir,
      tag: "v0.10.4-rc.3",
      commit: COMMIT,
      readEntry,
    });
    expect(
      failures.filter((f) => f.includes("embedded version in hoxay-macos")),
    ).toHaveLength(2);
  });

  test("fails on sha256 tamper", () => {
    const { dir, readEntry } = fixtureReleaseDir({
      tamper: (d) => {
        writeFileSync(join(d, "hoxay-macos-arm64.zip"), "tampered");
      },
    });
    const failures = verifyReleaseDir({
      dir,
      tag: "v0.10.4-rc.3",
      commit: COMMIT,
      readEntry,
    });
    expect(failures.some((f) => f.includes("sha256 mismatch"))).toBe(true);
    expect(failures.some((f) => f.includes("size mismatch"))).toBe(true);
  });

  test("fails on asset set mismatch and wrong commit", () => {
    const { dir, readEntry } = fixtureReleaseDir({
      assets: ["hoxay-macos-arm64.zip"],
    });
    const failures = verifyReleaseDir({
      dir,
      tag: "v0.10.4-rc.3",
      commit: "0".repeat(40),
      readEntry,
    });
    expect(failures.some((f) => f.includes("asset set mismatch"))).toBe(false);
    expect(failures.some((f) => f.includes("manifest.commit"))).toBe(true);
  });

  test("fails when a declared asset file is missing on disk", () => {
    const { dir, readEntry } = fixtureReleaseDir({});
    rmSync(join(dir, "hoxay-windows-x64.zip"));
    const failures = verifyReleaseDir({
      dir,
      tag: "v0.10.4-rc.3",
      commit: COMMIT,
      readEntry,
    });
    expect(failures.some((f) => f.includes("asset set mismatch"))).toBe(true);
    expect(failures.some((f) => f.includes("missing asset file"))).toBe(true);
  });

  test("fails when an asset is not a readable zip (the #1686 tar-mislabel class)", () => {
    const { dir } = fixtureReleaseDir({});
    // A POSIX tar mislabeled .zip makes `unzip -p` throw — the publish
    // gate must turn that into a failure, not skip the embedded check.
    const failures = verifyReleaseDir({
      dir,
      tag: "v0.10.4-rc.3",
      commit: COMMIT,
      readEntry: () => {
        throw new Error("cannot find zipfile directory");
      },
    });
    expect(
      failures.filter((f) => f.includes("cannot read")).length,
    ).toBeGreaterThan(0);
  });
});
