/**
 * Profile config dir for the Electron leg (#1279) — the same
 * resolution rule `keybinds::config_dir` implements for the Rust
 * legs and `docs/design/keybind-overrides.md` §1 states for every
 * leg: `HERDR_T3_CONFIG_DIR` (non-empty) wins, else the platform
 * `herdr-t3` dir.
 *
 * The previous fallback was `app.getPath("userData")` (`hoxay`),
 * which is NOT the shared dir — a `keybinds.json` placed where the
 * Rust legs look was invisible to Electron unless the env var was
 * set. Persisted identifiers keep the `herdr-t3` wire name per
 * AGENTS.md §1.
 */
import { homedir } from "node:os";
import { join } from "node:path";

export type ProfilePlatform = "macos" | "windows" | "other";

/** Pure resolver — `env`/`platform`/`homeDir` injectable for tests. */
export function resolveProfileConfigDir(
  env: Record<string, string | undefined>,
  platform: ProfilePlatform,
  homeDir: string | null,
): string | null {
  const override = env["HERDR_T3_CONFIG_DIR"]?.trim();
  if (override) return override;
  if (homeDir === null) return null;
  if (platform === "macos") {
    return join(homeDir, "Library", "Application Support", "herdr-t3");
  }
  if (platform === "windows") {
    // `!== undefined` mirrors Rust `var_os`: a set-but-empty var
    // still wins, exactly like the native legs.
    const appdata = env["APPDATA"];
    if (appdata !== undefined) return join(appdata, "herdr-t3");
    const local = env["LOCALAPPDATA"];
    if (local !== undefined) return join(local, "herdr-t3");
    return join(homeDir, "AppData", "Roaming", "herdr-t3");
  }
  // No trim — mirrors Rust `var_os` + `!is_empty`: whitespace-only
  // values are used literally, only the empty string falls through.
  const xdg = env["XDG_CONFIG_HOME"];
  if (xdg !== undefined && xdg !== "") return join(xdg, "herdr-t3");
  return join(homeDir, ".config", "herdr-t3");
}

function hostPlatform(): ProfilePlatform {
  if (process.platform === "darwin") return "macos";
  if (process.platform === "win32") return "windows";
  return "other";
}

/** Live resolution against this host's environment. */
export function profileConfigDir(): string | null {
  return resolveProfileConfigDir(process.env, hostPlatform(), homedir() || null);
}
