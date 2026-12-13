import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";

interface WindowSample {
  width: number;
  height: number;
  onscreen: boolean;
}

export const PRESENTED_CAPTURE_TOOL = "scripts/capture22/cpui.sh";
export const ISOLATED_WINDOWS_CAPTURE_TOOL = "scripts/verify/cpui-isolated.ps1";

export interface CaptureObservation {
  tool: typeof PRESENTED_CAPTURE_TOOL | typeof ISOLATED_WINDOWS_CAPTURE_TOOL;
  sha: string;
  viewport: { width: number; height: number };
  dpr: number | null;
  present: boolean;
  captureSha256: string;
}

export function observeCapture(
  identity: { commit: string; host: string },
  { before, after }: { before: WindowSample; after: WindowSample },
  png: Buffer,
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
  return {
    tool: PRESENTED_CAPTURE_TOOL,
    sha: identity.commit,
    viewport: { width, height },
    dpr,
    present: stable && before.onscreen === true && after.onscreen === true,
    captureSha256: createHash("sha256").update(png).digest("hex"),
  };
}

if (import.meta.main) {
  const [imagePath, identityPath, samplesPath] = process.argv.slice(2);
  const observation = observeCapture(
    JSON.parse(readFileSync(identityPath, "utf8")),
    JSON.parse(readFileSync(samplesPath, "utf8")),
    readFileSync(imagePath),
  );
  writeFileSync(`${imagePath}.json`, JSON.stringify(observation, null, 2) + "\n");
}
