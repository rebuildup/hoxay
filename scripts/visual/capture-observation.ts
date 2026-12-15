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
}

interface FixtureSamples {
  session: string;
  before: string;
  after: string;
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

const PNG_SIGNATURE = Buffer.from("89504e470d0a1a0a", "hex");

export function capturePixelSize(png: Buffer): { width: number; height: number } | null {
  if (png.length < 33 || !png.subarray(0, 8).equals(PNG_SIGNATURE) ||
      png.readUInt32BE(8) !== 13 || png.toString("ascii", 12, 16) !== "IHDR") return null;
  const width = png.readUInt32BE(16);
  const height = png.readUInt32BE(20);
  if (!width || width > 0x7fffffff || !height || height > 0x7fffffff) return null;

  let hasImageData = false;
  for (let offset = 8; offset + 12 <= png.length;) {
    const length = png.readUInt32BE(offset);
    const chunkType = png.toString("latin1", offset + 4, offset + 8);
    const crcOffset = offset + 8 + length;
    if (length > 0x7fffffff || crcOffset + 4 > png.length ||
        Bun.hash.crc32(png.subarray(offset + 4, crcOffset)) !== png.readUInt32BE(crcOffset)) return null;

    if (chunkType === "IHDR" && offset !== 8) return null;
    if (chunkType === "IDAT" && length > 0) hasImageData = true;
    offset = crcOffset + 4;
    if (chunkType === "IEND") {
      return hasImageData && length === 0 && offset === png.length ? { width, height } : null;
    }
  }
  return null;
}

export function observeCapture(
  identity: { commit: string; host: string },
  { before, after }: { before: WindowSample; after: WindowSample },
  png: Buffer,
  fixtureSamples?: FixtureSamples,
): CaptureObservation {
  const pixels = capturePixelSize(png);
  if (!pixels) throw new Error("expected a complete PNG capture with valid chunk checksums");
  if (identity.host !== "cpui") throw new Error("capture binary must identify as CPUI");
  const { width, height } = after;
  const scaleX = pixels.width / width;
  const scaleY = pixels.height / height;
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
  };
}

if (import.meta.main) {
  const [imagePath, identityPath, samplesPath, session, beforePath, afterPath] = process.argv.slice(2);
  if (imagePath === "fixture") {
    process.stdout.write(readFixtureSnapshot(identityPath, samplesPath, session));
  } else {
    const observation = observeCapture(
      JSON.parse(readFileSync(identityPath, "utf8")),
      JSON.parse(readFileSync(samplesPath, "utf8")),
      readFileSync(imagePath),
      session ? { session, before: readFileSync(beforePath, "utf8"), after: readFileSync(afterPath, "utf8") } : undefined,
    );
    writeFileSync(`${imagePath}.json`, JSON.stringify(observation, null, 2) + "\n");
  }
}
