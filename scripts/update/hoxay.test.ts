import { describe, expect, test } from "bun:test";
import { mkdtempSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  compareVersions,
  latestStableTag,
  parseLsRemoteTags,
  parsePendingFile,
  resolvePcSetupDir,
  stateDir,
} from "./hoxay.ts";

const LS_REMOTE = [
  "aaaa000000000000000000000000000000000001\trefs/tags/v0.9.0",
  "bbbb000000000000000000000000000000000002\trefs/tags/v0.9.0^{}",
  "cccc000000000000000000000000000000000003\trefs/tags/v0.10.0",
  "dddd000000000000000000000000000000000004\trefs/tags/v0.10.0-rc.1",
  "eeee000000000000000000000000000000000005\trefs/tags/v0.10.0-rc.1^{}",
  "ffff000000000000000000000000000000000006\trefs/tags/v1.0.0",
  "1111111111111111111111111111111111111111\trefs/tags/v1.0.0^{}",
  "2222222222222222222222222222222222222222\trefs/heads/main",
].join("\n");

describe("parseLsRemoteTags", () => {
  test("keeps stable vX.Y.Z tags only and prefers peeled commits", () => {
    const tags = parseLsRemoteTags(LS_REMOTE);
    expect(tags.map((t) => t.name)).toEqual(["v0.9.0", "v0.10.0", "v1.0.0"]);
    expect(tags[0].commit).toBe("bbbb000000000000000000000000000000000002");
    expect(tags[2].commit).toBe("1111111111111111111111111111111111111111");
  });
});

describe("latestStableTag / compareVersions", () => {
  test("picks the highest stable tag, ignoring prereleases", () => {
    const latest = latestStableTag(parseLsRemoteTags(LS_REMOTE));
    expect(latest?.name).toBe("v1.0.0");
  });

  test("semver ordering", () => {
    expect(compareVersions("v0.10.0", "v0.9.0")).toBe(1);
    expect(compareVersions("0.9.0", "v0.10.0")).toBe(-1);
    expect(compareVersions("v1.0.0", "v1.0.0")).toBe(0);
  });
});

describe("parsePendingFile", () => {
  test("parses the staged-update marker", () => {
    const p = parsePendingFile("name=v0.10.0\ncommit=abc123\nflavor=native\n");
    expect(p).toEqual({ name: "v0.10.0", commit: "abc123", flavor: "native" });
  });

  test("rejects malformed markers", () => {
    expect(parsePendingFile("name=v0.10.0\n")).toBeNull();
    expect(parsePendingFile("")).toBeNull();
  });
});

describe("path resolution", () => {
  test("stateDir honors HOXAY_STATE_DIR", () => {
    expect(stateDir({ HOXAY_STATE_DIR: "/tmp/hs" } as NodeJS.ProcessEnv)).toBe("/tmp/hs");
  });

  test("resolvePcSetupDir finds the deploy checkout", () => {
    const deploy = mkdtempSync(join(tmpdir(), "pc-setup-"));
    mkdirSync(join(deploy, "hoxay", "lifecycle"), { recursive: true });
    const script = process.platform === "win32" ? "update.ps1" : "update.sh";
    writeFileSync(join(deploy, "hoxay", "lifecycle", script), "");
    // With no override and no deploy checkout under an empty HOME, null.
    const emptyHome = mkdtempSync(join(tmpdir(), "no-deploy-"));
    expect(resolvePcSetupDir({
      PC_SETUP_DEPLOY_DIR: deploy,
      LOCALAPPDATA: emptyHome,
      XDG_DATA_HOME: emptyHome,
    } as NodeJS.ProcessEnv)).toBe(deploy);
    expect(
      resolvePcSetupDir({
        HOME: emptyHome,
        LOCALAPPDATA: emptyHome,
        XDG_DATA_HOME: join(emptyHome, ".local", "share"),
      } as NodeJS.ProcessEnv),
    ).toBeNull();
  });
});
