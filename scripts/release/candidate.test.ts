import { expect, test } from "bun:test";
import { candidateCommands } from "./candidate";

const commit = "1234567890abcdef1234567890abcdef12345678";
const version = "1.2.3";
const env = { REL_COMMIT: commit, PRODUCT_VERSION: version, PLATFORM: "macos-arm64" };

test("every supported host verifies its own packaged CPUI executable at the frozen identity", () => {
  for (const platform of ["macos-arm64", "macos-x64", "windows-x64"]) {
    const target = { ...env, PLATFORM: platform };
    const commands = candidateCommands(target, commit, version, (p) => p === platform);
    expect(commands).toEqual([
      ["scripts/build/native.ts", "--ui", "cpui", "--release"],
      ["scripts/release/package.ts", "--platform", platform],
      ["scripts/release/verify.ts", "--platform", platform, "--dist", "release-dist.noindex",
        "--version", version, "--commit", commit],
    ]);
    expect(() => candidateCommands(target, commit, version, () => false)).toThrow("Host cannot execute");
  }
});

test("reject missing, mismatched or overridden identity before a build", () => {
  for (const patch of [
    { REL_COMMIT: "" }, { REL_COMMIT: commit.slice(0, 8) },
    { PRODUCT_VERSION: "" }, { PRODUCT_VERSION: "1.2.4" },
    { PLATFORM: "" }, { PLATFORM: "windows-arm64" },
    ...["HOXAY_VERSION", "HOXAY_COMMIT", "HERDR_T3_COMMIT", "HOXAY_BUILD_TAG", "HERDR_T3_BUILD_TAG"]
      .map((key) => ({ [key]: "override" })),
  ]) {
    expect(() => candidateCommands({ ...env, ...patch }, commit, version, () => true)).toThrow();
  }
});
