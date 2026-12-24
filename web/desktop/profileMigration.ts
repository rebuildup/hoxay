/**
 * userData profile migration for the hoxay brand rename (issue #662,
 * ADR-0038 §2). Electron derives `userData` from the app name, so
 * `productName: herdr-t3 -> hoxay` moved the profile directory. On first
 * launch under the new name the legacy directory is copied forward once;
 * the legacy directory is retained untouched as the rollback path.
 *
 * Persisted keys (`herdr-t3:*` localStorage, file names) are unchanged,
 * so the copied profile works as-is. A failed copy must never block
 * startup — callers get "failed" and continue with a fresh profile.
 *
 * Electron creates the userData directory before the app becomes ready
 * (the entry script already sees it), so the legacy profile is copied
 * INTO the existing directory instead of into a not-yet-created one. The
 * copy runs once: a marker in the target records that it happened, and a
 * target that already holds user state is never overwritten.
 */
import { cpSync, existsSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export type ProfileMigrationResult = "copied" | "skipped" | "failed";

/** Marker written into the target profile after a successful copy. */
export const PROFILE_MIGRATION_MARKER = ".hoxay-profile-migration";

/**
 * True when the target profile already carries user state. A fresh
 * Electron profile only holds what Chromium itself creates at startup
 * ("Local State", caches); the app's own bridge status and the
 * renderer's localStorage mean the profile has been used.
 */
function isProfileInUse(dir: string): boolean {
  if (existsSync(join(dir, "bridge-status.json"))) return true;
  const leveldb = join(dir, "Local Storage", "leveldb");
  if (!existsSync(leveldb)) return false;
  try {
    return readdirSync(leveldb).length > 0;
  } catch {
    return true;
  }
}

export function adoptLegacyProfileDir(
  appDataDir: string,
  dirName: string,
  legacyDirName: string,
  log?: (level: "info" | "warn", stage: string, message: string) => void,
): ProfileMigrationResult {
  if (dirName === legacyDirName) return "skipped";
  const next = join(appDataDir, dirName);
  const legacy = join(appDataDir, legacyDirName);
  const marker = join(next, PROFILE_MIGRATION_MARKER);
  try {
    // Already migrated: the copy is one-shot, the live profile wins.
    if (existsSync(marker)) return "skipped";
    // Nothing to migrate from.
    if (!existsSync(legacy)) return "skipped";
    // The target profile has been used under the new name already —
    // overwriting it would drop the user's current settings.
    if (isProfileInUse(next)) {
      log?.(
        "warn",
        "userData.migrate-skipped",
        `${dirName} is already in use; ${legacyDirName} was not copied forward`,
      );
      return "skipped";
    }
    // `cpSync` copies the CONTENTS of the source into the destination when
    // the destination exists, so this merges the legacy profile into the
    // directory Electron already created.
    cpSync(legacy, next, { recursive: true, force: true });
    writeFileSync(marker, `${legacyDirName}\n${new Date().toISOString()}\n`);
    log?.("info", "userData.migrated", `${legacyDirName} -> ${dirName}`);
    return "copied";
  } catch (error) {
    log?.("warn", "userData.migrate-failed", error instanceof Error ? error.message : String(error));
    return "failed";
  }
}
