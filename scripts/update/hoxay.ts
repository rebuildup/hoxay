#!/usr/bin/env bun
/**
 * hoxay-update — user-driven update helper for the pc-setup managed install
 * (rebuildup/hoxay#1606).
 *
 * The user's everyday `~/Applications/hoxay.app` must stay independent of
 * development: this CLI only *detects* and *stages* new releases. The swap
 * into the apps dir and the relaunch happen exclusively through the
 * explicit `apply` command, which maps to `update.sh --apply` /
 * `update.ps1 -Apply` in rebuildup/pc-setup — the user's "update & restart"
 * choice. Nothing here ever kills or overwrites the running app.
 *
 *   bun scripts/update/hoxay.ts check     # installed vs latest v* tag
 *   bun scripts/update/hoxay.ts status    # current/previous/pending
 *   bun scripts/update/hoxay.ts stage [ref] [--flavor F] [--detach]
 *   bun scripts/update/hoxay.ts apply [ref]
 *   bun scripts/update/hoxay.ts rollback [args...]
 *
 * Env overrides: PC_SETUP_DEPLOY_DIR (pc-setup checkout, default
 * ~/.local/share/pc-setup/deploy), HOXAY_STATE_DIR, HOXAY_APPS_DIR,
 * HOXAY_REPO_URL.
 */
import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, openSync } from "node:fs";
import { homedir, platform } from "node:os";
import { join } from "node:path";

export const DEFAULT_REPO_URL = "https://github.com/rebuildup/hoxay.git";

export interface TagRef {
  name: string; // e.g. "v0.10.0"
  commit: string; // peeled commit sha when available
}

/** Parse `git ls-remote --tags` output into stable vX.Y.Z tags. */
export function parseLsRemoteTags(output: string): TagRef[] {
  const peeled = new Map<string, string>();
  const tags: TagRef[] = [];
  for (const line of output.split("\n")) {
    const m = line.match(/^([0-9a-f]{40})\trefs\/tags\/(\S+?)(\^\{\})?$/);
    if (!m) continue;
    const [, sha, ref, peeledMarker] = m;
    if (peeledMarker) {
      peeled.set(ref, sha);
      continue;
    }
    if (!/^v\d+\.\d+\.\d+$/.test(ref)) continue; // stable release tags only
    tags.push({ name: ref, commit: peeled.get(ref) ?? sha });
  }
  // A peeled ^{} line can arrive after its tag line in ls-remote output;
  // resolve commits in a second pass.
  for (const t of tags) {
    if (!peeled.has(t.name)) continue;
    t.commit = peeled.get(t.name)!;
  }
  return tags;
}

/** Highest stable semver tag, or null. */
export function latestStableTag(tags: TagRef[]): TagRef | null {
  const sorted = [...tags].sort((a, b) => compareVersions(a.name, b.name));
  return sorted.length ? sorted[sorted.length - 1] : null;
}

/** Compare "vX.Y.Z" (or bare "X.Y.Z") strings; returns -1/0/1. */
export function compareVersions(a: string, b: string): number {
  const pa = a.replace(/^v/, "").split(".").map(Number);
  const pb = b.replace(/^v/, "").split(".").map(Number);
  for (let i = 0; i < 3; i++) {
    const d = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (d !== 0) return d < 0 ? -1 : 1;
  }
  return 0;
}

export interface PendingUpdate {
  name: string;
  commit: string;
  flavor: string;
}

/** Parse the `$STATE_DIR/pending` marker written by install --stage-only. */
export function parsePendingFile(text: string): PendingUpdate | null {
  const kv = new Map<string, string>();
  for (const line of text.split("\n")) {
    const eq = line.indexOf("=");
    if (eq > 0) kv.set(line.slice(0, eq).trim(), line.slice(eq + 1).trim());
  }
  const name = kv.get("name");
  const flavor = kv.get("flavor");
  if (!name || !flavor) return null;
  return { name, commit: kv.get("commit") ?? "", flavor };
}

export function stateDir(env: NodeJS.ProcessEnv = process.env): string {
  if (env.HOXAY_STATE_DIR) return env.HOXAY_STATE_DIR;
  if (platform() === "win32") {
    return join(env.LOCALAPPDATA ?? join(homedir(), "AppData", "Local"), "hoxay");
  }
  return join(env.XDG_DATA_HOME ?? join(homedir(), ".local", "share"), "hoxay");
}

export function appsDir(env: NodeJS.ProcessEnv = process.env): string {
  // Windows installs select the release in place (no apps-dir staging);
  // HOXAY_APPS_DIR still overrides for tests/diagnostics.
  return env.HOXAY_APPS_DIR ?? join(homedir(), "Applications");
}

/** Locate the pc-setup deploy checkout that owns the hoxay lifecycle. */
export function resolvePcSetupDir(env: NodeJS.ProcessEnv = process.env): string | null {
  const candidates = [
    env.PC_SETUP_DEPLOY_DIR,
    platform() === "win32"
      ? join(env.LOCALAPPDATA ?? join(homedir(), "AppData", "Local"), "pc-setup", "deploy")
      : join(env.XDG_DATA_HOME ?? join(homedir(), ".local", "share"), "pc-setup", "deploy"),
  ].filter((p): p is string => Boolean(p));
  for (const dir of candidates) {
    const lifecycle = join(dir, "hoxay", "lifecycle");
    if (existsSync(join(lifecycle, platform() === "win32" ? "update.ps1" : "update.sh"))) {
      return dir;
    }
  }
  return null;
}

function readTrim(path: string): string {
  try {
    return readFileSync(path, "utf8").trim();
  } catch {
    return "";
  }
}

export interface InstallStatus {
  stateDir: string;
  current: string;
  previous: string;
  flavor: string;
  installedCommit: string;
  pending: PendingUpdate | null;
  managedApp: string;
}

export function readStatus(env: NodeJS.ProcessEnv = process.env): InstallStatus {
  const dir = stateDir(env);
  const pendingPath = join(dir, "pending");
  const pendingText = existsSync(pendingPath) ? readFileSync(pendingPath, "utf8") : "";
  const installedLines = readTrim(join(dir, "installed")).split("\n");
  return {
    stateDir: dir,
    current: readTrim(join(dir, "current")),
    previous: readTrim(join(dir, "previous")),
    flavor: readTrim(join(dir, "flavor")) || "electron",
    installedCommit: installedLines[1] ?? "",
    pending: pendingText ? parsePendingFile(pendingText) : null,
    managedApp: readTrim(join(dir, "current_app")),
  };
}

function latestTagFromRemote(repoUrl: string): TagRef | null {
  const res = spawnSync("git", ["ls-remote", "--tags", repoUrl, "refs/tags/v*"], {
    encoding: "utf8",
    timeout: 30_000,
  });
  if (res.status !== 0) return null;
  return latestStableTag(parseLsRemoteTags(res.stdout));
}

function usage(): never {
  console.error(
    "usage: hoxay-update <check|status|stage|apply|rollback> [args]\n" +
      "  check                 installed release vs latest stable tag\n" +
      "  status                current/previous/pending state\n" +
      "  stage [ref] [--flavor F] [--detach]\n" +
      "  apply [ref]           explicit update & restart (user consent)\n" +
      "  rollback [args]       pass through to pc-setup rollback",
  );
  process.exit(2);
}

async function main(): Promise<void> {
  const [cmd, ...rest] = process.argv.slice(2);
  const env = process.env;

  switch (cmd) {
    case "check": {
      const status = readStatus(env);
      const repoUrl = env.HOXAY_REPO_URL ?? DEFAULT_REPO_URL;
      const latest = latestTagFromRemote(repoUrl);
      console.log(`state_dir: ${status.stateDir}`);
      console.log(`current:   ${status.current || "(none)"} (${status.flavor})`);
      if (status.installedCommit) console.log(`installed commit: ${status.installedCommit}`);
      if (status.pending) {
        console.log(
          `pending:   ${status.pending.name} (${status.pending.commit.slice(0, 12)} ${status.pending.flavor}) — run 'apply' to update & restart`,
        );
      }
      if (!latest) {
        console.log("latest:    (could not resolve remote tags)");
        return;
      }
      console.log(`latest:    ${latest.name} (${latest.commit.slice(0, 12)})`);
      const upToDate =
        status.installedCommit !== "" && status.installedCommit === latest.commit;
      console.log(upToDate ? "status:    up to date" : "status:    update available — run 'stage' then 'apply'");
      return;
    }

    case "status": {
      const s = readStatus(env);
      console.log(`state_dir:  ${s.stateDir}`);
      console.log(`apps_dir:   ${appsDir(env)}`);
      console.log(`current:    ${s.current || "(none)"}`);
      console.log(`previous:   ${s.previous || "(none)"}`);
      console.log(`flavor:     ${s.flavor}`);
      console.log(`installed:  ${s.installedCommit || "(unknown)"}`);
      console.log(
        `pending:    ${s.pending ? `${s.pending.name} (${s.pending.flavor})` : "(none)"}`,
      );
      console.log(`app_path:   ${s.managedApp || "(none)"}`);
      return;
    }

    case "stage": {
      const deploy = resolvePcSetupDir(env);
      if (!deploy) {
        console.error("pc-setup deploy checkout not found (set PC_SETUP_DEPLOY_DIR).");
        process.exit(1);
      }
      const detach = rest.includes("--detach");
      const args = rest.filter((a) => a !== "--detach");
      const isWin = platform() === "win32";
      const lifecycleDir = join(deploy, "hoxay", "lifecycle");
      const script = join(lifecycleDir, isWin ? "update.ps1" : "update.sh");
      const cmdArgs = isWin
        ? ["-NoProfile", "-File", script, ...args]
        : [script, ...args];
      const bin = isWin ? "pwsh" : "bash";
      if (detach && !isWin) {
        // Stage quietly in the background: build output lands in the
        // pc-setup log; `status`/`check` report the pending marker when
        // the build finishes. Never touches the running app.
        const logDir = join(stateDir(env), "logs");
        mkdirSync(logDir, { recursive: true });
        const logFile = join(logDir, `update-stage-${Date.now()}.log`);
        const fd = openSync(logFile, "a");
        const child = spawn(bin, cmdArgs, {
          detached: true,
          stdio: ["ignore", fd, fd],
        });
        child.unref();
        console.log(`staging in background (pid ${child.pid}); log: ${logFile}`);
        return;
      }
      const res = spawnSync(bin, cmdArgs, { stdio: "inherit" });
      process.exit(res.status ?? 1);
    }

    case "apply": {
      // The ONLY command that may swap the bundle and relaunch — it maps
      // to the user-consent verb in pc-setup. Agents must not run this on
      // the user's behalf (rebuildup/hoxay#1606).
      const deploy = resolvePcSetupDir(env);
      if (!deploy) {
        console.error("pc-setup deploy checkout not found (set PC_SETUP_DEPLOY_DIR).");
        process.exit(1);
      }
      const isWin = platform() === "win32";
      const lifecycleDir = join(deploy, "hoxay", "lifecycle");
      const script = join(lifecycleDir, isWin ? "update.ps1" : "update.sh");
      const args = isWin ? ["-NoProfile", "-File", script, "-Apply", ...rest] : [script, "--apply", ...rest];
      const res = spawnSync(isWin ? "pwsh" : "bash", args, { stdio: "inherit" });
      process.exit(res.status ?? 1);
    }

    case "rollback": {
      const deploy = resolvePcSetupDir(env);
      if (!deploy) {
        console.error("pc-setup deploy checkout not found (set PC_SETUP_DEPLOY_DIR).");
        process.exit(1);
      }
      const isWin = platform() === "win32";
      const script = join(deploy, "hoxay", "lifecycle", isWin ? "rollback.ps1" : "rollback.sh");
      const args = isWin
        ? ["-NoProfile", "-File", script, ...rest]
        : [script, ...rest];
      const res = spawnSync(isWin ? "pwsh" : "bash", args, { stdio: "inherit" });
      process.exit(res.status ?? 1);
    }

    default:
      usage();
  }
}

if (import.meta.main) {
  main().catch((err) => {
    console.error(err instanceof Error ? err.message : String(err));
    process.exit(1);
  });
}
