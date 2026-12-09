#!/usr/bin/env bun
/**
 * State-matched GPUI capture driver (issue #809, program #801).
 *
 * Drives the REAL `herdr-ui` window through the `HOXAY_UI_RPC`
 * JSON-lines transport (crates/herdr-ui/src/core/ui_rpc.rs) and
 * screencaptures each state — the GPUI leg of the Electron↔GPUI
 * comparison matrix that `./capture.sh` could not reach
 * (it only captured fixture-initial).
 *
 *   isolated herdr session (same fixture seed as capture-gpui.sh /
 *   capture-evidence.ts)
 *     -> cargo build -p herdr-ui -> herdr-ui with HOXAY_UI_RPC=1
 *     -> JSON-lines act/observe per state -> settle -> screencapture
 *     -> manifest.json recording every step + reply
 *
 * Usage:
 *   bun scripts/gpui/capture-states.ts [outDir]
 *
 *   outDir default: docs/design/evidence/gpui-states
 *   env: UI_SESSION (default ht3gpui — dedicated fixture session),
 *        HERDR_SOCKET (optional reuse; must resolve under
 *        sessions/<UI_SESSION>/),
 *        GPUI_SETTLE_MS (per-state settle, default 1200),
 *        UI_BUDGET_RUN / UI_LEASE_FILE (watchdog/lease, same as
 *        capture-gpui.sh),
 *        GPUI_STATES (comma-separated state-name filter).
 *
 * Honest-scope note: verbs the transport does not implement yet
 * (context menus, notices, right-panel surfaces, narrow viewport)
 * are recorded in the manifest as `skipped` with the missing verb —
 * never captured as if they ran.
 */
import { spawn, spawnSync } from "bun";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const ROOT = join(import.meta.dir, "../..");
const OUT = process.argv[2] ?? join(ROOT, "docs/design/evidence/gpui-states");
const SESSION = process.env.UI_SESSION ?? "ht3gpui";
const SOCK =
  process.env.HERDR_SOCKET ??
  join(process.env.HOME!, ".config/herdr/sessions", SESSION, "herdr.sock");
const SETTLE_MS = Number(process.env.GPUI_SETTLE_MS ?? 1200);

if (!SOCK.includes(`/sessions/${SESSION}/`)) {
  console.error(`capture-gpui-states: HERDR_SOCKET '${SOCK}' is not session '${SESSION}'`);
  process.exit(1);
}
if (process.platform !== "darwin") {
  console.error("capture-gpui-states: macOS leg only (Windows capture is B7)");
  process.exit(1);
}

const only = process.env.GPUI_STATES?.split(",").map((s) => s.trim());

/* ------------------------------ fixture ------------------------------ */

import { existsSync as pathExists } from "node:fs";

/** Ensure the isolated herdr server is up (capture-gpui.sh parity). */
function ensureServer() {
  if (pathExists(SOCK)) return;
  const srv = spawn(["herdr", "--session", SESSION, "server"], {
    stdout: "ignore",
    stderr: "ignore",
  });
  srv.unref();
  const deadline = Date.now() + 30000;
  while (!pathExists(SOCK)) {
    if (Date.now() > deadline) throw new Error(`herdr session socket did not appear: ${SOCK}`);
    spawnSync(["sleep", "0.5"]);
  }
}

function herdr(args: string[]): any {
  const r = spawnSync(["herdr", "--session", SESSION, ...args], { stdout: "pipe" });
  if (r.exitCode !== 0) throw new Error(`herdr ${args[0]} failed: ${r.stderr.toString()}`);
  const out = r.stdout.toString().trim();
  // `pane run` and a few mutating verbs answer with no body on
  // success — empty stdout is data, not failure.
  if (!out) return {};
  return JSON.parse(out).result;
}

/** `workspace list` until the fresh server answers (socket ≠ ready). */
function waitReady() {
  const deadline = Date.now() + 30000;
  for (;;) {
    try {
      const r = herdr(["workspace", "list"]);
      if (Array.isArray(r?.workspaces)) return;
    } catch {
      /* not ready */
    }
    if (Date.now() > deadline) throw new Error("herdr server never became ready");
    spawnSync(["sleep", "0.5"]);
  }
}

/** Same seed as capture-gpui.sh: two workspaces, scrollback-rich panes. */
function seedFixture() {
  for (const ws of herdr(["workspace", "list"]).workspaces) {
    herdr(["workspace", "close", ws.workspace_id]);
  }
  const a = herdr(["workspace", "create", "--label", "ui-a", "--no-focus"]);
  const b = herdr(["workspace", "create", "--label", "ui-b", "--no-focus"]);
  const paneA = a.root_pane.pane_id as string;
  const paneB = b.root_pane.pane_id as string;
  herdr(["pane", "run", paneA, "seq 1 400; cat"]);
  herdr(["pane", "run", paneB, "seq 101 500; cat"]);
  // Wait for scrollback like the shell script does.
  const deadline = Date.now() + 30000;
  for (const p of [paneA, paneB]) {
    for (;;) {
      const max = herdr(["pane", "get", p]).pane.scroll.max_offset_from_bottom as number;
      if (max > 300 || Date.now() > deadline) break;
      spawnSync(["sleep", "0.5"]);
    }
  }
  return {
    workspaces: [a.workspace.workspace_id as string, b.workspace.workspace_id as string],
    panes: [paneA, paneB],
  };
}

/* --------------------------- RPC transport ---------------------------- */

// Occlusion-proof capture (issue #809 r4): `screencapture -R` grabs
// whatever is on screen — a floating dialog from any app (observed:
// an Adobe After Effects panel) silently replaces canvas pixels.
// `-l<windowid>` captures only the herdr-ui window's own surface, so
// overlapping windows cannot contaminate evidence. The window id is
// resolved once per run via scripts/window/gpui-id.swift and refetched
// if a capture fails (window recreation edge cases).
let windowId: string | null = null;
let appPid: number | null = null;

function resolveWindowId(): string {
  const swift = join(ROOT, "window/gpui-id.swift");
  const r = spawnSync(["swift", swift, String(appPid)]);
  const id = new TextDecoder().decode(r.stdout).trim().split("\n")[0];
  if (r.exitCode !== 0 || !/^\d+$/.test(id)) {
    throw new Error(
      `gpui-window-id failed: ${new TextDecoder().decode(r.stderr)}`,
    );
  }
  return id;
}

// `-l<windowid>` captures the window's backing store, but gpui gates its
// display link on NSWindowOcclusionStateVisible: a fully occluded or
// never-presented window keeps its last (possibly all-black) frame
// forever. Re-raise the app before every capture so the surface is
// on-screen and a fresh frame has presented.
function ensureWindowVisible() {
  spawnSync([
    "osascript",
    "-e",
    'tell application "System Events" to set frontmost of first process whose name is "herdr-ui" to true',
  ]);
  spawnSync(["sleep", "0.4"]);
}

function captureWindow(shot: string) {
  for (let attempt = 0; attempt < 2; attempt++) {
    ensureWindowVisible();
    windowId ??= resolveWindowId();
    const r = spawnSync(["screencapture", "-o", "-x", `-l${windowId}`, shot]);
    if (r.exitCode === 0) return;
    windowId = null; // refetch once — the window may have been recreated
  }
  throw new Error(`screencapture -l failed for ${shot}`);
}

/**
 * gpui's display link is gated on NSWindowOcclusionStateVisible: an
 * occluded window stops rendering entirely and `screencapture -l`
 * keeps returning its last (possibly never-painted, all-black) frame.
 * Observed live: chrome painted in the first frames, then the window
 * was covered and every later capture stayed black — including a
 * terminal that had mounted but never got a frame to paint into.
 * Wait until the forensics clock reports a fresh render before
 * screenshotting; throw rather than commit stale evidence.
 */
async function waitForLiveFrame(ctx: Ctx) {
  const renderCount = async () => {
    const r = await ctx.rpc({ cmd: "observe", assert: "state.render" });
    return (r.value as { renders?: number } | undefined)?.renders ?? -1;
  };
  const before = await renderCount();
  // Renders are invalidate-driven, not vsync: force one with a
  // state-neutral pair of toggles, then require the counter to move.
  // A frozen counter means the display link is dead (occluded window)
  // and `screencapture -l` would return a stale frame.
  await ctx.rpc({ cmd: "act", action: "sidebar.toggle" });
  await ctx.rpc({ cmd: "act", action: "sidebar.toggle" });
  const deadline = Date.now() + 10000;
  for (;;) {
    ensureWindowVisible();
    const now = await renderCount();
    if (now > before) return;
    if (Date.now() > deadline) {
      throw new Error(
        `window never repainted (renders ${before}→${now}) — ` +
          `display link is occlusion-gated; bring the herdr-ui window on-screen`,
      );
    }
    await new Promise((res) => setTimeout(res, 250));
  }
}

interface RpcReply {
  id: number;
  ok: boolean;
  value?: unknown;
  error?: string;
}

function startApp() {
  const env: Record<string, string> = {
    ...process.env,
    HERDR_SOCKET: SOCK,
    XDG_STATE_HOME: "/tmp/hoxay-gpui-states-state",
    HERDR_T3_CONFIG_DIR: "/tmp/hoxay-gpui-states-state/cfg",
    HOXAY_UI_RPC: "1",
    HERDR_UI_WINDOW_SIZE: "1440x900",
    HERDR_UI_WINDOW_POSITION: "40,40",
  } as Record<string, string>;
  const bin = join(ROOT, "target/debug/herdr-ui");
  if (!existsSync(bin)) throw new Error(`herdr-ui not built: ${bin} (cargo build -p herdr-ui)`);
  const proc = spawn([bin], { stdin: "pipe", stdout: "pipe", stderr: "inherit", env });
  let nextId = 1;
  const pending = new Map<number, (r: RpcReply) => void>();
  const decoder = new TextDecoder();
  let buf = "";
  void (async () => {
    const reader = (proc.stdout as unknown as ReadableStream<Uint8Array>).getReader();
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      buf += decoder.decode(value, { stream: true });
      let nl: number;
      while ((nl = buf.indexOf("\n")) >= 0) {
        const line = buf.slice(0, nl).trim();
        buf = buf.slice(nl + 1);
        if (!line) continue;
        try {
          const msg = JSON.parse(line) as RpcReply;
          pending.get(msg.id)?.(msg);
          pending.delete(msg.id);
        } catch {
          /* non-JSON stdout noise */
        }
      }
    }
  })();
  const stdin = proc.stdin as unknown as { write(s: string): void; flush(): void };
  const rpc = (req: Record<string, unknown>, timeoutMs = 10000): Promise<RpcReply> =>
    new Promise((resolve, reject) => {
      const id = nextId++;
      const timer = setTimeout(() => reject(new Error(`rpc timeout: ${JSON.stringify(req)}`)), timeoutMs);
      pending.set(id, (r) => {
        clearTimeout(timer);
        resolve(r);
      });
      stdin.write(`${JSON.stringify({ id, ...req })}\n`);
      stdin.flush();
    });
  return { proc, rpc };
}

/* ------------------------------ states ------------------------------- */

interface Ctx {
  rpc: (req: Record<string, unknown>) => Promise<RpcReply>;
  ws: string[];
  log: unknown[];
}

type Step =
  | { act: string; params?: Record<string, unknown> }
  | { observe: string }
  | { wait_ms: number };

interface StateDef {
  name: string;
  file: string;
  steps: Step[];
  /** Per-state settle override (default GPUI_SETTLE_MS/1200). */
  settle_ms?: number;
  /** When set, the state is recorded skipped — transport gap. */
  skip?: string;
}

async function runState(ctx: Ctx, state: StateDef) {
  if (state.skip) {
    ctx.log.push({ state: state.name, skipped: state.skip });
    console.log(`skip ${state.name}: ${state.skip}`);
    return;
  }
  for (const step of state.steps) {
    if ("wait_ms" in step) {
      spawnSync(["sleep", String(step.wait_ms / 1000)]);
      continue;
    }
    if ("observe" in step) {
      const r = await ctx.rpc({ cmd: "observe", assert: step.observe });
      ctx.log.push({ state: state.name, observe: step.observe, reply: r });
      continue;
    }
    const r = await ctx.rpc({ cmd: "act", action: step.act, params: step.params ?? {} });
    ctx.log.push({ state: state.name, act: step.act, reply: r });
    if (!r.ok) throw new Error(`${state.name}: act ${step.act} failed: ${r.error}`);
  }
  spawnSync(["sleep", String((state.settle_ms ?? SETTLE_MS) / 1000)]);
  await waitForLiveFrame(ctx);
  // Post-gate diagnostics: terminal mount/subscription/row counts and
  // the frame counter prove the canvas had live content at capture
  // time — a black canvas with `subscribed:true, rows>0` is a paint
  // defect, while `rows:0`/missing keys is an attach defect.
  const dbg = await ctx.rpc({ cmd: "observe", assert: "state.debug" });
  ctx.log.push({ state: state.name, observe: "state.debug@capture", reply: dbg });
  const shot = join(OUT, `${state.file}.png`);
  captureWindow(shot);
  console.log(`captured ${shot}`);
}

function states(ws: string[]): StateDef[] {
  const [a, b] = ws;
  return [
    {
      name: "shell-default",
      file: "01-shell-default",
      steps: [{ observe: "state.connected" }, { wait_ms: 500 }],
    },
    {
      name: "workspace-b-selected",
      file: "02-workspace-b",
      steps: [{ act: "select.workspace", params: { id: b } }, { observe: "state.selected_workspace" }],
    },
    {
      name: "workspace-a-selected",
      file: "03-workspace-a",
      steps: [{ act: "select.workspace", params: { id: a } }, { observe: "state.selected_workspace" }],
    },
    {
      name: "sidebar-collapsed",
      file: "04-sidebar-collapsed",
      steps: [{ act: "sidebar.toggle" }, { observe: "state.sidebar_open" }],
    },
    {
      name: "sidebar-restored",
      file: "05-sidebar-restored",
      steps: [{ act: "sidebar.toggle" }, { observe: "state.sidebar_open" }],
    },
    {
      name: "command-palette",
      file: "06-command-palette",
      steps: [{ act: "palette.toggle" }, { observe: "state.palette_open" }],
    },
    {
      name: "palette-closed",
      file: "07-palette-closed",
      steps: [{ act: "palette.toggle" }, { observe: "state.palette_open" }],
    },
    {
      name: "goto-picker",
      file: "08-goto-picker",
      steps: [{ act: "goto.open" }, { observe: "state.goto_open" }],
    },
    {
      name: "goto-closed",
      file: "09-goto-closed",
      steps: [{ act: "goto.close" }, { observe: "state.goto_open" }],
    },
    {
      name: "settings-general",
      file: "10-settings-general",
      steps: [{ act: "settings.open" }, { observe: "state.settings_section" }],
    },
    {
      name: "settings-appearance",
      file: "11-settings-appearance",
      steps: [{ act: "settings.open", params: { section: "appearance" } }, { observe: "state.settings_section" }],
    },
    {
      name: "settings-closed",
      file: "12-settings-closed",
      steps: [{ act: "settings.close" }, { observe: "state.settings_open" }],
    },
    {
      name: "settings-terminal",
      file: "34-settings-terminal",
      steps: [
        { act: "settings.open", params: { section: "terminal" } },
        { observe: "state.settings_section" },
      ],
    },
    {
      name: "settings-connections",
      file: "35-settings-connections",
      steps: [
        { act: "settings.open", params: { section: "connections" } },
        { observe: "state.settings_section" },
      ],
    },
    {
      name: "settings-diagnostics",
      file: "36-settings-diagnostics",
      steps: [
        { act: "settings.open", params: { section: "diagnostics" } },
        { observe: "state.settings_section" },
      ],
    },
    {
      name: "settings-sections-closed",
      file: "37-settings-closed",
      steps: [{ act: "settings.close" }, { observe: "state.settings_open" }],
    },
    {
      name: "pane-split-right",
      file: "13-pane-split-right",
      steps: [{ act: "pane.split", params: { direction: "right" } }, { wait_ms: 800 }],
    },
    {
      name: "pane-zoomed",
      file: "14-pane-zoomed",
      steps: [
        { act: "pane.zoom" },
        // pane.zoom is an async bridge_rpc — without a settle the
        // observe reads the pre-toggle snapshot (r4 manifest showed
        // inverted zoomed values).
        { wait_ms: 800 },
        { observe: "state.zoomed" },
      ],
    },
    {
      name: "pane-unzoomed",
      file: "15-pane-unzoomed",
      steps: [
        { act: "pane.zoom" },
        { wait_ms: 800 },
        { observe: "state.zoomed" },
      ],
    },
    {
      name: "theme-light",
      file: "16-theme-light",
      steps: [{ act: "appearance.set", params: { mode: "light" } }, { observe: "state.appearance_mode" }],
    },
    {
      name: "theme-dark",
      file: "17-theme-dark",
      steps: [{ act: "appearance.set", params: { mode: "dark" } }, { observe: "state.appearance_mode" }],
    },
    {
      name: "theme-system",
      file: "18-theme-system",
      steps: [{ act: "appearance.set", params: { mode: "system" } }, { observe: "state.appearance_mode" }],
    },
    {
      name: "context-menu-workspace",
      file: "19-context-menu-workspace",
      steps: [
        { act: "contextmenu.open", params: { kind: "workspace", id: a } },
        { observe: "state.context_menu_open" },
      ],
    },
    {
      name: "context-menu-pane",
      file: "20-context-menu-pane",
      steps: [
        { act: "contextmenu.close" },
        { act: "contextmenu.open", params: { kind: "pane" } },
        { observe: "state.context_menu_open" },
      ],
    },
    {
      name: "context-menu-closed",
      file: "21-context-menu-closed",
      steps: [{ act: "contextmenu.close" }, { observe: "state.context_menu_open" }],
    },
    {
      // Paired with the Electron leg's workspace-menu → Rename… shot.
      name: "rename-dialog",
      file: "30-rename-dialog",
      steps: [
        { act: "dialog.rename", params: { id: a } },
        { observe: "state.dialog_open" },
      ],
    },
    {
      name: "rename-closed",
      file: "31-rename-closed",
      steps: [{ act: "dialog.close" }, { observe: "state.dialog_open" }],
    },
    {
      // Paired with the Electron leg's workspace-menu → Close →
      // confirm dialog shot; needs confirmCloseWorkspace enabled on
      // both legs (restored by the next state).
      name: "confirm-close-dialog",
      file: "32-confirm-close-dialog",
      steps: [
        { act: "settings.set-confirm-close", params: { enabled: true } },
        { act: "workspace.close-request", params: { id: a } },
        { observe: "state.dialog_open" },
      ],
    },
    {
      name: "confirm-close-closed",
      file: "33-confirm-close-closed",
      steps: [
        { act: "dialog.close" },
        { act: "settings.set-confirm-close", params: { enabled: false } },
        { observe: "state.dialog_open" },
      ],
    },
    {
      name: "right-panel-plugins",
      file: "22-right-panel-plugins",
      steps: [
        { act: "panel.open", params: { surface: "plugins" } },
        { observe: "state.panel_open" },
      ],
    },
    {
      name: "right-panel-closed",
      file: "23-right-panel-closed",
      steps: [{ act: "panel.close" }, { observe: "state.panel_open" }],
    },
    {
      name: "notices-toast",
      file: "24-notices-toast",
      // Extra settle: the toast mounts on the next frame after the
      // act; one observed run captured before the frame presented.
      settle_ms: 2500,
      steps: [
        {
          act: "notice.push",
          params: {
            kind: "attention",
            status: "blocked",
            agent: "claude",
            title: "Agent needs input",
            body: "hoxay · workspace-a",
            context: "workspace-a · local",
            action_label: "Open",
          },
        },
        { observe: "state.notices" },
      ],
    },
    {
      name: "notices-cleared",
      file: "25-notices-cleared",
      steps: [{ act: "notice.clear" }, { observe: "state.notices" }],
    },
    {
      // Electron leg uses 480x800; GPUI's window_min_size floors at
      // 640x480, so 680x800 is the narrowest honest capture — still
      // under the 768/980 breakpoints (inline shelves + panel sheet).
      name: "narrow-viewport",
      file: "26-narrow-viewport",
      steps: [
        { act: "window.resize", params: { width: 680, height: 800 } },
        { observe: "state.viewport" },
      ],
    },
    {
      // Matched pair for the Electron leg's mobile-sheet shot: at
      // 680px (<768) `sidebar_is_mobile` routes the toggle to the
      // offcanvas sheet (`sidebar_open_mobile`), not the docked rail.
      name: "narrow-sheet",
      file: "29-narrow-sheet",
      steps: [
        { act: "sidebar.toggle" },
        { observe: "state.sidebar_open_mobile" },
      ],
    },
    {
      name: "window-restored",
      file: "27-window-restored",
      steps: [
        { act: "window.resize", params: { width: 1440, height: 900 } },
        { observe: "state.viewport" },
      ],
    },
    {
      // Shared-surface pair for the Electron leg: GPUI renders the
      // honest #806 placeholder body ("opens as a dialog…") inside
      // the real docked container; Electron renders the live Usage
      // surface. Container chrome pairs; the body delta is the
      // recorded #716 boundary, not a defect.
      name: "right-panel-usage",
      file: "28-right-panel-usage",
      steps: [
        { act: "panel.open", params: { surface: "usage" } },
        { observe: "state.panel_open" },
      ],
    },
  ];
}

/* -------------------------------- main -------------------------------- */

mkdirSync(OUT, { recursive: true });
ensureServer();
waitReady();
const fixture = seedFixture();
console.log(`seeded ${SESSION}: ${fixture.workspaces.join(", ")}`);

// Build check — the transport lives in the binary.
const build = spawnSync(["cargo", "build", "-p", "herdr-ui", "--quiet"], { cwd: ROOT });
if (build.exitCode !== 0) throw new Error("cargo build -p herdr-ui failed");

const { proc, rpc } = startApp();
appPid = proc.pid ?? null;
const log: unknown[] = [];
const ctx: Ctx = { rpc, ws: fixture.workspaces, log };

// Wait for the bridge + first frame, then raise the window.
await new Promise((r) => setTimeout(r, 5000));
spawnSync([
  "osascript",
  "-e",
  'tell application "System Events" to set frontmost of first process whose name is "herdr-ui" to true',
]);
await new Promise((r) => setTimeout(r, 800));

// The Electron leg pins `herdr-t3:appearance=dark` before the 01–15
// series (capture-evidence.ts) so theme-dependent states are a
// matched pair — mirror it here. The 16–18 cycle then sets
// light → dark → system on both legs identically.
const appearancePin = await rpc({
  cmd: "act",
  action: "appearance.set",
  params: { mode: "dark" },
});
if (!appearancePin.ok) {
  throw new Error(`appearance.set dark pin failed: ${appearancePin.error}`);
}
await new Promise((r) => setTimeout(r, 500));

try {
  const defs = states(fixture.workspaces).filter(
    (s) => !only || only.includes(s.name),
  );
  for (const s of defs) await runState(ctx, s);
} finally {
  try {
    await rpc({ cmd: "shutdown" }, 3000);
  } catch {
    /* already gone */
  }
  proc.kill();
}

writeFileSync(
  join(OUT, "manifest.json"),
  JSON.stringify(
    {
      generated_at: new Date().toISOString(),
      session: SESSION,
      socket: SOCK,
      fixture,
      settle_ms: SETTLE_MS,
      log,
    },
    null,
    1,
  ),
);
console.log(`done: ${OUT} (${log.length} log entries)`);
