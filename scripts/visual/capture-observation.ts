import { createHash } from "node:crypto";
import { lstatSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";

interface WindowSample {
  width: number;
  height: number;
  onscreen: boolean;
}

export interface CaptureObservation {
  tool: "scripts/capture22/cpui.sh";
  sha: string;
  viewport: { width: number; height: number };
  dpr: number | null;
  present: boolean;
  captureSha256: string;
  fixture?: { session: string; sha256: string } | null;
  theme?: "dark" | "light" | null;
}

interface FixtureSamples {
  session: string;
  before: string;
  after: string;
}

interface ThemeSamples {
  captureId: string;
  pid: number;
  before: string;
  after: string;
}

function observedTheme(samples: ThemeSamples, commit: string): CaptureObservation["theme"] {
  const read = (log: string) => {
    const events: ("dark" | "light")[] = [];
    for (const line of log.split("\n")) {
      if (!line.includes(samples.captureId) || !line.includes("app.capture_theme")) continue;
      try {
        const event = JSON.parse(line);
        if (event.captureId !== samples.captureId || event.stage !== "app.capture_theme") continue;
        if (event.pid !== samples.pid || event.commit !== commit ||
            (event.theme !== "dark" && event.theme !== "light")) return null;
        events.push(event.theme);
      } catch {
        return null;
      }
    }
    return events;
  };
  const before = read(samples.before);
  const after = read(samples.after);
  // Comparing the transition histories also catches dark → light → dark.
  return before?.length && after && before.length === after.length && before.every((theme, index) => theme === after[index])
    ? before.at(-1)
    : null;
}

function canonicalJson(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`;
  if (value !== null && typeof value === "object") {
    const record = value as Record<string, unknown>;
    return `{${Object.keys(record).sort().map((key) => `${JSON.stringify(key)}:${canonicalJson(record[key])}`).join(",")}}`;
  }
  return JSON.stringify(value);
}

export function fixtureSnapshotSha256(response: string): string {
  const { id, error, result } = JSON.parse(response);
  const snapshot = result?.snapshot;
  if (id !== "cli:api:snapshot" || error != null || result?.type !== "session_snapshot" ||
      !Number.isInteger(snapshot?.protocol) ||
      !["workspaces", "tabs", "panes", "layouts", "agents"].every((key) => Array.isArray(snapshot[key]))) {
    throw new Error("expected a successful herdr session snapshot");
  }
  return createHash("sha256").update(canonicalJson(snapshot)).digest("hex");
}

function readFixtureSnapshot(socket: string, session: string, herdr: string): string {
  const sessionDir = realpathSync(dirname(socket));
  const path = join(sessionDir, basename(socket));
  if (!session || session === "default" || !/^[\w.-]+$/.test(session) ||
      basename(path) !== "herdr.sock" || basename(sessionDir) !== session ||
      basename(dirname(sessionDir)) !== "sessions" || !lstatSync(path).isSocket()) {
    throw new Error("Pen capture requires the isolated named fixture's herdr socket");
  }
  const env: NodeJS.ProcessEnv = { ...process.env, HERDR_SOCKET_PATH: path };
  delete env.HERDR_SESSION;
  const result = Bun.spawnSync([herdr, "api", "snapshot"], {
    env,
    timeout: 3000,
    stderr: "pipe",
  });
  if (!result.success) {
    const detail = result.stderr.toString("utf8").trim().slice(0, 512);
    throw new Error(`could not read the herdr fixture snapshot (exit ${result.exitCode}): ${detail}`);
  }
  const response = result.stdout.toString("utf8");
  fixtureSnapshotSha256(response);
  return response;
}

export function observeCapture(
  identity: { commit: string; host: string },
  { before, after }: { before: WindowSample; after: WindowSample },
  png: Buffer,
  fixtureSamples?: FixtureSamples,
  themeSamples?: ThemeSamples,
): CaptureObservation {
  const signature = Buffer.from("89504e470d0a1a0a", "hex");
  if (png.length < 24 || !png.subarray(0, 8).equals(signature) || png.toString("ascii", 12, 16) !== "IHDR") {
    throw new Error("expected a PNG capture with an IHDR header");
  }
  if (identity.host !== "cpui") throw new Error("capture binary must identify as CPUI");
  const { width, height } = after;
  const scaleX = png.readUInt32BE(16) / width;
  const scaleY = png.readUInt32BE(20) / height;
  const stable = before.width === width && before.height === height;
  const dpr = stable && Number.isFinite(scaleX) && scaleX > 0 && scaleX === scaleY ? scaleX : null;
  const fixtureBefore = fixtureSamples && fixtureSnapshotSha256(fixtureSamples.before);
  const fixtureAfter = fixtureSamples && fixtureSnapshotSha256(fixtureSamples.after);
  return {
    tool: "scripts/capture22/cpui.sh",
    sha: identity.commit,
    viewport: { width, height },
    dpr,
    present: stable && before.onscreen === true && after.onscreen === true,
    captureSha256: createHash("sha256").update(png).digest("hex"),
    fixture: fixtureSamples && fixtureBefore && fixtureBefore === fixtureAfter
      ? { session: fixtureSamples.session, sha256: fixtureBefore }
      : null,
    theme: themeSamples ? observedTheme(themeSamples, identity.commit) : null,
  };
}

if (import.meta.main) {
  const [imagePath, identityPath, samplesPath, session, beforePath, afterPath, captureId, pid, themeBefore, themeAfter] = process.argv.slice(2);
  if (imagePath === "fixture") {
    process.stdout.write(readFixtureSnapshot(identityPath, samplesPath, session));
  } else {
    const observation = observeCapture(
      JSON.parse(readFileSync(identityPath, "utf8")),
      JSON.parse(readFileSync(samplesPath, "utf8")),
      readFileSync(imagePath),
      session ? { session, before: readFileSync(beforePath, "utf8"), after: readFileSync(afterPath, "utf8") } : undefined,
      captureId ? { captureId, pid: Number(pid), before: readFileSync(themeBefore, "utf8"), after: readFileSync(themeAfter, "utf8") } : undefined,
    );
    writeFileSync(`${imagePath}.json`, JSON.stringify(observation, null, 2) + "\n");
  }
}
