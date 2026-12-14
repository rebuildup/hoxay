import { createHash } from "node:crypto";
import { lstatSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";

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
  fixture?: { session: string; sha256: string } | null;
  theme?: "dark" | "light" | null;
  shell?: CaptureShell | null;
  window?: CaptureWindow | null;
}

const WINDOW_MODES = ["windowed", "maximized", "fullscreen"] as const;

export interface CaptureWindow {
  platform: string;
  mode: (typeof WINDOW_MODES)[number];
  sidebarHeaderVisible: boolean;
}

export function isCaptureWindow(value: unknown): value is CaptureWindow {
  if (!value || typeof value !== "object") return false;
  const window = value as CaptureWindow;
  return typeof window.platform === "string" && window.platform.length > 0 &&
    WINDOW_MODES.includes(window.mode) && typeof window.sidebarHeaderVisible === "boolean";
}

const CANVAS_STATES = ["live", "settings", "stale", "down", "disabled", "error", "connecting", "loading", "empty-workspace", "empty-pane"] as const;
const RIGHT_PANEL_STATES = ["closed", "docked", "sheet"] as const;
const OVERLAY_KINDS = [
  "workspace-menu", "device-menu", "device-add-tooltip", "agent-menu", "agent-hover-card", "close-workspace",
  "pane-actions", "tab-menu", "add-panel-surface", "pane-menu", "rename", "pane-message",
  "pane-copy", "command-palette", "keyboard-help",
] as const;
const TAB_MENU_ACTIONS = ["focus", "rename", "move-left", "move-right", "close"] as const;

const WORKSPACE_MENU_ACTIONS = ["focus", "rename", "new-workspace", "copy-id", "close"] as const;

const PANE_MENU_ACTIONS = [
  "focus", "split-right", "split-down", "zoom", "details", "copy-output", "edit-scrollback", "clear", "close",
] as const;

interface CaptureTabMenuItem {
  action: (typeof TAB_MENU_ACTIONS)[number];
  enabled: boolean;
  highlighted: boolean;
}

interface CaptureOverlay {
  kind: (typeof OVERLAY_KINDS)[number];
  machineId: string | null;
  targetId: string | null;
  tabItems?: CaptureTabMenuItem[];
  workspaceItems?: { action: (typeof WORKSPACE_MENU_ACTIONS)[number]; highlighted: boolean }[];
  paneItems?: { action: (typeof PANE_MENU_ACTIONS)[number] | "unzoom"; highlighted: boolean }[];
  deviceItems?: [
    { action: "connect" | "disconnect"; highlighted: boolean },
    { action: "new-workspace"; highlighted: boolean },
  ];
}

export interface CaptureShell {
  machine: string;
  canvas: (typeof CANVAS_STATES)[number];
  workspaceId: string | null;
  tabId: string | null;
  focusedPaneId: string | null;
  visiblePaneIds: string[];
  zoomed: boolean;
  sidebarOpen: boolean;
  rightPanel: (typeof RIGHT_PANEL_STATES)[number];
  overlays: CaptureOverlay[];
}

function isOptionalId(id: unknown): boolean {
  return id === null || (typeof id === "string" && id.length > 0);
}

function isCaptureOverlay(value: unknown): value is CaptureOverlay {
  if (!value || typeof value !== "object") return false;
  const overlay = value as CaptureOverlay;
  if (!OVERLAY_KINDS.includes(overlay.kind) || ![overlay.machineId, overlay.targetId].every(isOptionalId)) return false;
  if (overlay.kind === "pane-menu") {
    const items = overlay.paneItems;
    return overlay.machineId !== null && overlay.targetId !== null &&
      overlay.tabItems === undefined && overlay.deviceItems === undefined && overlay.workspaceItems === undefined &&
      Array.isArray(items) && items.length === PANE_MENU_ACTIONS.length &&
      items.every((item, index) => item && typeof item.highlighted === "boolean" &&
        (item.action === PANE_MENU_ACTIONS[index] || (PANE_MENU_ACTIONS[index] === "zoom" && item.action === "unzoom")));
  }
  if (overlay.paneItems !== undefined) return false;
  if (overlay.kind === "workspace-menu") {
    const items = overlay.workspaceItems;
    return overlay.machineId !== null && overlay.targetId !== null &&
      overlay.tabItems === undefined && overlay.deviceItems === undefined &&
      Array.isArray(items) && items.length === WORKSPACE_MENU_ACTIONS.length &&
      items.every((item, index) => item?.action === WORKSPACE_MENU_ACTIONS[index] &&
        typeof item.highlighted === "boolean");
  }
  if (overlay.workspaceItems !== undefined) return false;
  if (overlay.kind === "device-menu") {
    const items = overlay.deviceItems;
    return overlay.machineId !== null && overlay.targetId === null && overlay.tabItems === undefined &&
      Array.isArray(items) && items.length === 2 &&
      (items[0]?.action === "connect" || items[0]?.action === "disconnect") &&
      items[1]?.action === "new-workspace" &&
      typeof items[0].highlighted === "boolean" && typeof items[1].highlighted === "boolean";
  }
  if (overlay.deviceItems !== undefined) return false;
  if (overlay.kind !== "tab-menu") return overlay.tabItems === undefined;
  return overlay.machineId !== null && overlay.targetId !== null &&
    Array.isArray(overlay.tabItems) && overlay.tabItems.length === TAB_MENU_ACTIONS.length &&
    overlay.tabItems.every((item, index) => item && item.action === TAB_MENU_ACTIONS[index] &&
      typeof item.enabled === "boolean" && typeof item.highlighted === "boolean" &&
      (item.enabled || !item.highlighted));
}

export function isCaptureShell(value: unknown): value is CaptureShell {
  if (!value || typeof value !== "object") return false;
  const shell = value as CaptureShell;
  return typeof shell.machine === "string" && shell.machine.length > 0 &&
    CANVAS_STATES.includes(shell.canvas) && RIGHT_PANEL_STATES.includes(shell.rightPanel) &&
    [shell.workspaceId, shell.tabId, shell.focusedPaneId].every(isOptionalId) &&
    Array.isArray(shell.visiblePaneIds) && shell.visiblePaneIds.every((id) => typeof id === "string" && id.length > 0) &&
    new Set(shell.visiblePaneIds).size === shell.visiblePaneIds.length &&
    (shell.focusedPaneId === null || shell.visiblePaneIds.includes(shell.focusedPaneId)) &&
    typeof shell.zoomed === "boolean" && typeof shell.sidebarOpen === "boolean" &&
    Array.isArray(shell.overlays) && shell.overlays.every(isCaptureOverlay);
}

interface FixtureSamples {
  session: string;
  before: string;
  after: string;
}

interface FrameSamples {
  captureId: string;
  pid: number;
  before: string;
  after: string;
}

function observedFrame(samples: FrameSamples, commit: string) {
  const read = (log: string) => {
    const events: { theme: "dark" | "light"; shell: CaptureShell; window?: CaptureWindow }[] = [];
    for (const line of log.split("\n")) {
      if (!line.includes(samples.captureId) || !line.includes("app.capture_frame")) continue;
      try {
        const event = JSON.parse(line);
        if (event.captureId !== samples.captureId || event.stage !== "app.capture_frame") continue;
        if (event.pid !== samples.pid || event.commit !== commit ||
            (event.theme !== "dark" && event.theme !== "light") || !isCaptureShell(event.shell) ||
            (event.window !== undefined && !isCaptureWindow(event.window))) return null;
        events.push({ theme: event.theme, shell: event.shell, ...(event.window && { window: event.window }) });
      } catch {
        return null;
      }
    }
    return events;
  };
  const before = read(samples.before);
  const after = read(samples.after);
  // The complete history detects a change even when the final state returns to its initial value.
  return before?.length && after && canonicalJson(before) === canonicalJson(after)
    ? before.at(-1)
    : null;
}

export function canonicalJson(value: unknown): string {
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

export function fixtureSocketPath(socket: string, session: string, platform = process.platform): string {
  const windows = platform === "win32";
  const invalid = () => new Error("Pen capture requires the isolated named fixture's herdr socket");
  if (!/^[\w.-]+$/.test(session) || (windows ? session.toLowerCase() : session) === "default" ||
      basename(socket) !== "herdr.sock") throw invalid();

  const sessionDir = realpathSync(dirname(socket));
  const path = join(sessionDir, basename(socket));
  if (basename(sessionDir) !== session || basename(dirname(sessionDir)) !== "sessions") throw invalid();
  const endpoint = lstatSync(path, { throwIfNoEntry: false });
  // Windows uses a marker file with the same path as the named pipe suffix.
  // Require the ownership marker before treating an ordinary file as a test endpoint.
  const fixtureMarker = join(sessionDir, ".hoxay-live-fixture");
  const fixtureEndpoint = windows
    ? endpoint?.isFile() && lstatSync(fixtureMarker, { throwIfNoEntry: false })?.isFile()
    : endpoint?.isSocket();
  if (!fixtureEndpoint) throw invalid();
  return path;
}

function readFixtureSnapshot(socket: string, session: string, herdr: string): string {
  const path = fixtureSocketPath(socket, session);
  const env: NodeJS.ProcessEnv = { ...process.env, HERDR_SOCKET_PATH: path };
  delete env.HERDR_SESSION;
  delete env.HERDR_SOCKET;
  delete env.HERDR_CLIENT_SOCKET_PATH;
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
  frameSamples?: FrameSamples,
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
  const frame = frameSamples && observedFrame(frameSamples, identity.commit);
  return {
    tool: PRESENTED_CAPTURE_TOOL,
    sha: identity.commit,
    viewport: { width, height },
    dpr,
    present: stable && before.onscreen === true && after.onscreen === true,
    captureSha256: createHash("sha256").update(png).digest("hex"),
    fixture: fixtureSamples && fixtureBefore && fixtureBefore === fixtureAfter
      ? { session: fixtureSamples.session, sha256: fixtureBefore }
      : null,
    theme: frame?.theme ?? null,
    shell: frame?.shell ?? null,
    window: frame?.window ?? null,
  };
}

if (import.meta.main) {
  const [imagePath, identityPath, samplesPath, session, beforePath, afterPath, captureId, pid, frameBefore, frameAfter] = process.argv.slice(2);
  if (imagePath === "fixture") {
    process.stdout.write(readFixtureSnapshot(identityPath, samplesPath, session));
  } else {
    const observation = observeCapture(
      JSON.parse(readFileSync(identityPath, "utf8")),
      JSON.parse(readFileSync(samplesPath, "utf8")),
      readFileSync(imagePath),
      session ? { session, before: readFileSync(beforePath, "utf8"), after: readFileSync(afterPath, "utf8") } : undefined,
      captureId ? { captureId, pid: Number(pid), before: readFileSync(frameBefore, "utf8"), after: readFileSync(frameAfter, "utf8") } : undefined,
    );
    writeFileSync(`${imagePath}.json`, JSON.stringify(observation, null, 2) + "\n");
  }
}
