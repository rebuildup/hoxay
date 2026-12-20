import { describe, expect, test } from "bun:test";
import { join } from "node:path";
import { resolveProfileConfigDir } from "./configDir.ts";

/**
 * #1279 regression: the Electron leg must resolve `<config>/keybinds.json`
 * under the same rule `keybinds::config_dir` implements for the Rust
 * legs — `HERDR_T3_CONFIG_DIR` wins, else the platform `herdr-t3` dir.
 * The old `userData` fallback (`hoxay`) was a different directory, so an
 * override file the Rust legs read was invisible to Electron.
 */
describe("resolveProfileConfigDir (#1279)", () => {
  const HOME = "/home/u";

  test("HERDR_T3_CONFIG_DIR wins on every platform", () => {
    for (const platform of ["macos", "windows", "other"] as const) {
      expect(
        resolveProfileConfigDir({ HERDR_T3_CONFIG_DIR: "/tmp/cfg" }, platform, HOME),
      ).toBe("/tmp/cfg");
    }
  });

  test("empty or whitespace override falls through to the platform dir", () => {
    expect(
      resolveProfileConfigDir({ HERDR_T3_CONFIG_DIR: "   " }, "macos", HOME),
    ).toBe(join(HOME, "Library", "Application Support", "herdr-t3"));
  });

  test("macOS resolves ~/Library/Application Support/herdr-t3", () => {
    expect(resolveProfileConfigDir({}, "macos", HOME)).toBe(
      join(HOME, "Library", "Application Support", "herdr-t3"),
    );
  });

  test("Windows prefers APPDATA, then LOCALAPPDATA, then ~/AppData/Roaming", () => {
    expect(
      resolveProfileConfigDir({ APPDATA: "C:/AppData/Roaming" }, "windows", HOME),
    ).toBe(join("C:/AppData/Roaming", "herdr-t3"));
    expect(
      resolveProfileConfigDir({ LOCALAPPDATA: "C:/AppData/Local" }, "windows", HOME),
    ).toBe(join("C:/AppData/Local", "herdr-t3"));
    expect(resolveProfileConfigDir({}, "windows", HOME)).toBe(
      join(HOME, "AppData", "Roaming", "herdr-t3"),
    );
  });

  test("other platforms honor XDG_CONFIG_HOME then ~/.config", () => {
    expect(
      resolveProfileConfigDir({ XDG_CONFIG_HOME: "/xdg" }, "other", HOME),
    ).toBe(join("/xdg", "herdr-t3"));
    expect(resolveProfileConfigDir({}, "other", HOME)).toBe(
      join(HOME, ".config", "herdr-t3"),
    );
    // Empty XDG falls through, matching the Rust `!is_empty` check.
    expect(
      resolveProfileConfigDir({ XDG_CONFIG_HOME: "" }, "other", HOME),
    ).toBe(join(HOME, ".config", "herdr-t3"));
  });

  test("no home dir and no override resolves to null", () => {
    expect(resolveProfileConfigDir({}, "macos", null)).toBeNull();
  });
});
