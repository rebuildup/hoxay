/*
 * State-by-state screenshot capture for docs/design/conformance/verification.md.
 * Drives the dev build (vite :5737 proxying the bridge) through headless
 * Chrome via CDP. Never point this at the maintainer's live herdr session —
 * run it against an isolated HERDR_SOCKET (e.g. ht3probe).
 *
 * Usage: bun run capture-evidence.ts [outDir] [baseUrl]
 *
 * Isolation (issue #356): the harness refuses to run unless the target is
 * explicitly isolated — set HERDR_SOCKET (or HERDR_VERIFY_SESSION/
 * HERDR_SESSION, or pass --session/--socket) to the same isolated session
 * the dev bridge was started with. /api/health is checked so a mismatch
 * between this env and the server's env cannot silently capture the live
 * session.
 */
import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { assertBridgeTargetIsolated } from "../guard/verify.ts";

// Positional args are outDir/baseUrl; --session/--socket consume a value.
const VALUE_FLAGS = new Set(["--session", "--socket"]);
const positional: string[] = [];
for (let i = 2; i < process.argv.length; i++) {
  const arg = process.argv[i];
  if (VALUE_FLAGS.has(arg)) {
    i += 1;
    continue;
  }
  if (arg?.startsWith("--")) continue;
  positional.push(arg);
}
const OUT = positional[0] ?? "docs/design/evidence/56";
const BASE = positional[1] ?? "http://localhost:5737/";
const CHROME =
  process.env.CHROME ??
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const PORT = 9333;

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

// Deadline-bounded poll for UI state (issue #626): fixed sleeps raced
// paint under load and produced blank evidence captures. Every wait-for-
// condition below goes through this; UI_BUDGET_CAPTURE_MS overrides the
// per-wait deadline (default 60s, generous for cold vite transforms).
const CAPTURE_TIMEOUT_MS = Number(process.env.UI_BUDGET_CAPTURE_MS ?? 60_000);

async function waitFor(
  expr: string,
  label: string,
  timeoutMs = CAPTURE_TIMEOUT_MS,
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    try {
      if ((await evaluate(expr)) === true) return;
    } catch {
      // Navigation/context loss mid-poll is "not yet", not a failure.
    }
    if (Date.now() >= deadline) {
      throw new Error(`timed out waiting for ${label} (${timeoutMs}ms)`);
    }
    await sleep(250);
  }
}

async function launchChrome() {
  const proc = Bun.spawn(
    [
      CHROME,
      "--headless=new",
      `--remote-debugging-port=${PORT}`,
      "--no-first-run",
      "--user-data-dir=" + (process.env.HERDR_T3_CDP_PROFILE ?? `${process.env.HOME}/.cache/herdr-t3-cdp`),
      "about:blank",
    ],
    { stdout: "ignore", stderr: "pipe" },
  );
  // Wait for the DevTools endpoint.
  for (let i = 0; i < 50; i++) {
    try {
      const res = await fetch(`http://127.0.0.1:${PORT}/json/list`);
      const targets = (await res.json()) as { type: string; url: string }[];
      if (targets.some((t) => t.type === "page")) return proc;
    } catch {}
    await sleep(200);
  }
  proc.kill();
  throw new Error("chrome devtools endpoint never came up");
}

let seq = 0;
const pending = new Map<
  number,
  { resolve: (v: unknown) => void; reject: (e: unknown) => void }
>();
let ws: WebSocket;

function send(method: string, params: Record<string, unknown> = {}): Promise<unknown> {
  const id = ++seq;
  ws.send(JSON.stringify({ id, method, params }));
  return new Promise((res, rej) => pending.set(id, { resolve: res, reject: rej }));
}

async function evaluate(expression: string): Promise<unknown> {
  const res = (await send("Runtime.evaluate", {
    expression,
    awaitPromise: true,
    returnByValue: true,
  })) as { result?: { value?: unknown }; exceptionDetails?: unknown };
  if (res.exceptionDetails) {
    throw new Error(`evaluate failed: ${JSON.stringify(res.exceptionDetails)}`);
  }
  return res.result?.value;
}

async function key(keyName: string, code: string, vk: number, modifiers = 0) {
  for (const type of ["keyDown", "keyUp"] as const) {
    await send("Input.dispatchKeyEvent", {
      type,
      key: keyName,
      code,
      windowsVirtualKeyCode: vk,
      modifiers,
    });
  }
}

async function shot(name: string) {
  // Let the compositor present at least two frames before reading pixels —
  // captureScreenshot can otherwise return the pre-paint surface (blank).
  await evaluate(
    `new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))`,
  );
  const res = (await send("Page.captureScreenshot", { format: "png" })) as {
    data: string;
  };
  const buf = Buffer.from(res.data, "base64");
  // A uniform-color 2880x1800 PNG compresses to a few KB; any real UI state
  // is far larger. Treat tiny captures as the blank-frame defect, not data.
  if (buf.length < 15_000) {
    throw new Error(
      `blank capture rejected: ${name}.png is only ${buf.length} bytes`,
    );
  }
  writeFileSync(join(OUT, `${name}.png`), buf);
  console.log(`captured ${name}.png`);
}

const click = (selector: string) =>
  evaluate(`document.querySelector(${JSON.stringify(selector)})?.click()`);
const contextMenu = (selector: string) =>
  evaluate(`(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    if (!el) return false;
    const r = el.getBoundingClientRect();
    el.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: r.x + r.width / 2, clientY: r.y + r.height / 2 }));
    return true;
  })()`);
// Click the sidebar row whose label contains `text` (workspace or
// agent row — `data-sidebar-row` carries the entity id as its value).
const clickRow = (text: string) =>
  evaluate(`(() => {
    const rows = [...document.querySelectorAll('[data-sidebar-row]')];
    const el = rows.find((b) => b.textContent.includes(${JSON.stringify(text)}));
    if (!el) return false;
    el.click();
    return true;
  })()`);
// Right-click the sidebar row whose label contains `text` (falls back to
// the first row so the script works against any seeded session).
const contextMenuRow = (text: string) =>
  evaluate(`(() => {
    const rows = [...document.querySelectorAll('[data-sidebar-row]')];
    const el = rows.find((b) => b.textContent.includes(${JSON.stringify(text)})) ?? rows[0];
    if (!el) return false;
    const r = el.getBoundingClientRect();
    el.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: r.x + r.width / 2, clientY: r.y + r.height / 2 }));
    return true;
  })()`);
// Open the palette and click the item whose label contains `text`.
const paletteRun = async (text: string) => {
  await key("k", "KeyK", 75, 4);
  await waitFor(
    `document.querySelector('[data-slot="command-dialog-popup"]') !== null`,
    "command palette open",
    15_000,
  );
  const ok = await evaluate(`(() => {
    const el = [...document.querySelectorAll('[data-slot="command-item"], [data-slot="autocomplete-item"]')]
      .find((b) => b.textContent.toLowerCase().includes(${JSON.stringify(text.toLowerCase())}));
    if (!el) return [...document.querySelectorAll("[data-slot]")].map(e=>e.dataset.slot).slice(0,40);
    el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    return true;
  })()`);
  if (ok !== true) console.log(`palette item "${text}" not found:`, JSON.stringify(ok));
  await waitFor(
    `document.querySelector('[data-slot="command-dialog-popup"]') === null`,
    "command palette closed",
    15_000,
  );
};

// App-level readiness after navigate/reload: the sidebar has rendered
// real content (workspace rows, the resolved empty state, or a live
// terminal surface) — not the pre-snapshot "connecting" shell.
const waitForAppReady = () =>
  waitFor(
    `document.querySelectorAll('[data-sidebar-row]').length > 0 ||
     document.body.textContent.includes('No workspaces yet') ||
     document.querySelector('.ghostty-surface') !== null`,
    "app ready (sidebar snapshot rendered)",
  );

// Fail loudly when a capture would show a state the UI never reached.
// Polls until the deadline — a fixed sleep here raced slow renders.
const assertDom = async (expr: string, label: string) => {
  try {
    await waitFor(expr, label, 15_000);
    console.log(`${label}: OK`);
  } catch {
    console.log(`${label}: FAILED`);
    throw new Error(`DOM assertion failed: ${label}`);
  }
};

// Optional fixture reseed (issue #809 r3): the GPUI leg reseeds the
// fixture before every run; without the same reset here the Electron
// leg captures whatever session state the previous leg left behind
// (extra split panes, changed focus). UI_RESEED=1 performs the
// identical seed as scripts/gpui/capture-states.ts — only for the
// dedicated comparison fixture, never arbitrary sessions.
const RESEED_SESSION = process.env.UI_RESEED === "1" ? "ht3gpui" : null;

function herdrCli(args: string[]): any {
  const r = spawnSync("herdr", ["--session", RESEED_SESSION!, ...args], {
    encoding: "utf8",
  });
  if (r.status !== 0) {
    throw new Error(`herdr ${args[0]} failed: ${r.stderr}`);
  }
  const out = r.stdout.toString().trim();
  return out ? JSON.parse(out).result : {};
}

function reseedFixture() {
  for (const ws of herdrCli(["workspace", "list"]).workspaces) {
    herdrCli(["workspace", "close", ws.workspace_id]);
  }
  const a = herdrCli(["workspace", "create", "--label", "ui-a", "--no-focus"]);
  const b = herdrCli(["workspace", "create", "--label", "ui-b", "--no-focus"]);
  const paneA = a.root_pane.pane_id as string;
  const paneB = b.root_pane.pane_id as string;
  herdrCli(["pane", "run", paneA, "seq 1 400; cat"]);
  herdrCli(["pane", "run", paneB, "seq 101 500; cat"]);
  const deadline = Date.now() + 30_000;
  for (const p of [paneA, paneB]) {
    for (;;) {
      const max = herdrCli(["pane", "get", p]).pane.scroll
        .max_offset_from_bottom as number;
      if (max > 300 || Date.now() > deadline) break;
      spawnSync("sleep", ["0.5"]);
    }
  }
  console.log(
    `reseeded ${RESEED_SESSION}: ${a.workspace.workspace_id}, ${b.workspace.workspace_id}`,
  );
}

async function main() {
  mkdirSync(OUT, { recursive: true });
  try {
    await assertBridgeTargetIsolated(BASE, { argv: process.argv.slice(2) });
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(2);
  }
  if (RESEED_SESSION) reseedFixture();
  const chrome = await launchChrome();
  try {
    const targets = (await (
      await fetch(`http://127.0.0.1:${PORT}/json/list`)
    ).json()) as { type: string; webSocketDebuggerUrl: string }[];
    const page = targets.find((t) => t.type === "page")!;
    ws = new WebSocket(page.webSocketDebuggerUrl);
    await new Promise((r) => (ws.onopen = r));
    ws.onmessage = (ev) => {
      const msg = JSON.parse(String(ev.data));
      if (msg.id && pending.has(msg.id)) {
        const p = pending.get(msg.id)!;
        pending.delete(msg.id);
        // CDP errors must not resolve silently — a dropped input event
        // would otherwise produce silently-wrong evidence screenshots.
        if (msg.error) p.reject(new Error(`CDP ${msg.error.code}: ${msg.error.message}`));
        else p.resolve(msg.result);
      }
    };
    await send("Page.enable");
    await send("Runtime.enable");
    await send("Emulation.setDeviceMetricsOverride", {
      width: 1440,
      height: 900,
      deviceScaleFactor: 2,
      mobile: false,
    });

    await send("Page.navigate", { url: BASE });
    await waitForAppReady();
    // The GPUI parity reference renders dark; pin the appearance before the
    // first shot so the 01–08 series is a matched-theme pair, not "system".
    await evaluate(`localStorage.setItem("herdr-t3:appearance", "dark")`);
    await send("Page.navigate", { url: BASE });
    await waitForAppReady();
    // Shot names match the GPUI state matrix (scripts/gpui/capture-states.ts)
    // so scripts/evidence/compare.py pairs them automatically (#809).
    await shot("01-shell-default");

    // Workspace select pair — the ht3gpui fixture labels its two
    // workspaces ui-a / ui-b (capture-gpui-states.ts seeds them).
    if ((await clickRow("ui-b")) !== true) throw new Error("workspace ui-b row not found");
    await sleep(600);
    await shot("02-workspace-b");
    if ((await clickRow("ui-a")) !== true) throw new Error("workspace ui-a row not found");
    await sleep(600);
    await shot("03-workspace-a");

    // Collapse the sidebar via the topbar trigger. The CDP profile persists
    // localStorage (`herdr-t3:sidebar-open`), so normalize to expanded first —
    // a previous run may have left the sidebar collapsed.
    const sidebarState = () =>
      evaluate(`document.querySelector('[data-slot="sidebar"]')?.dataset.state`);
    if ((await sidebarState()) === "collapsed") {
      await click('[data-slot="sidebar-trigger"]');
      await sleep(600);
    }
    await click('[data-slot="sidebar-trigger"]');
    await sleep(600);
    await assertDom(
      `document.querySelector('[data-slot="sidebar"][data-state="collapsed"]') !== null`,
      "sidebar collapsed",
    );
    await shot("04-sidebar-collapsed");
    await click('[data-slot="sidebar-trigger"]');
    await sleep(600);
    await assertDom(
      `document.querySelector('[data-slot="sidebar"][data-state="collapsed"]') === null`,
      "sidebar restored",
    );
    await shot("05-sidebar-restored");

    // Command palette.
    await key("k", "KeyK", 75, 4);
    await sleep(700);
    await assertDom(
      `document.querySelector('[data-slot="command-dialog-popup"]') !== null`,
      "command palette open",
    );
    await shot("06-command-palette");
    await key("Escape", "Escape", 27);
    await sleep(400);

    // Go-to picker — palette item "Go to workspace, tab or pane…"
    // (drillIn opens the goto dialog once the palette closes).
    await key("k", "KeyK", 75, 4);
    await waitFor(
      `document.querySelector('[data-slot="command-dialog-popup"]') !== null`,
      "command palette open for goto",
      15_000,
    );
    const gotoClicked = await evaluate(`(() => {
      const el = [...document.querySelectorAll('[data-slot="command-item"], [data-slot="autocomplete-item"]')]
        .find((b) => b.textContent.toLowerCase().includes("go to workspace"));
      el?.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
      return !!el;
    })()`);
    if (gotoClicked !== true) throw new Error("goto palette item not found");
    await waitFor(
      `document.querySelector('[data-goto-dialog="true"]') !== null`,
      "goto picker open",
      15_000,
    );
    await shot("08-goto-picker");
    await key("Escape", "Escape", 27);
    await sleep(400);

    // Settings modal — hash route #/settings[/<section>] (router.ts).
    await evaluate(`location.hash = "#/settings"`);
    await waitFor(
      `document.querySelector('[data-slot="settings-row"]') !== null`,
      "settings general open",
      15_000,
    );
    await shot("10-settings-general");
    await evaluate(`location.hash = "#/settings/appearance"`);
    await sleep(600);
    await shot("11-settings-appearance");
    // Additional section pairs for GPUI 34–36.
    for (const [section, file] of [
      ["terminal", "34-settings-terminal"],
      ["connections", "35-settings-connections"],
      ["diagnostics", "36-settings-diagnostics"],
    ] as const) {
      await evaluate(`location.hash = "#/settings/${section}"`);
      await sleep(600);
      await shot(file);
    }
    const backClicked = await evaluate(
      `document.querySelector('[aria-label="Back to workspaces"]')?.click() ?? false`,
    );
    await waitFor(
      `document.querySelector('[data-slot="settings-row"]') === null`,
      "settings closed",
      15_000,
    );
    void backClicked;
    await shot("12-settings-closed");

    // Workspace context menu on the ui-a row (ht3gpui fixture label).
    await contextMenuRow("ui-a");
    await sleep(600);
    await assertDom(`document.querySelectorAll('[role="menu"]').length > 0`, "workspace context menu open");
    await shot("19-context-menu-workspace");
    await key("Escape", "Escape", 27);
    await sleep(400);

    // Pane context menu (first terminal surface in the canvas).
    await contextMenu(".ghostty-surface");
    await sleep(600);
    await assertDom(`document.querySelectorAll('[role="menu"]').length > 0`, "pane context menu open");
    await shot("20-context-menu-pane");
    await key("Escape", "Escape", 27);
    await sleep(400);

    // Rename-dialog pair for GPUI 30-rename-dialog: workspace row
    // context menu → "Rename…" opens the shared RenameDialog.
    await contextMenuRow("ui-a");
    await sleep(600);
    await assertDom(`document.querySelectorAll('[role="menu"]').length > 0`, "workspace context menu open (rename)");
    const renameClicked = await evaluate(`(() => {
      const el = [...document.querySelectorAll('[role="menuitem"]')]
        .find((e) => e.textContent.includes('Rename'));
      if (!el) return false;
      el.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
      return true;
    })()`);
    if (renameClicked !== true) throw new Error("Rename menu item not found");
    await assertDom(
      `document.querySelector('[data-slot="dialog-popup"]') !== null`,
      "rename dialog open",
    );
    await shot("30-rename-dialog");
    await key("Escape", "Escape", 27);
    await waitFor(
      `document.querySelector('[data-slot="dialog-popup"]') === null`,
      "rename dialog closed",
      15_000,
    );

    // Confirm-close-dialog pair for GPUI 32-confirm-close-dialog:
    // enable confirmCloseWorkspace through the real settings store
    // (localStorage-backed), then workspace menu → Close → the
    // WorkspaceSidebar confirm Dialog. Restored afterwards.
    await evaluate(`(async () => {
      const s = await import('/src/lib/settings.ts');
      s.setGeneralSettings({ confirmCloseWorkspace: true });
    })()`);
    await contextMenuRow("ui-a");
    await sleep(600);
    await assertDom(`document.querySelectorAll('[role="menu"]').length > 0`, "workspace context menu open (close)");
    const closeClicked = await evaluate(`(() => {
      const el = [...document.querySelectorAll('[role="menuitem"]')]
        .find((e) => e.textContent.trim().endsWith('Close'));
      if (!el) return false;
      el.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
      return true;
    })()`);
    if (closeClicked !== true) throw new Error("Close menu item not found");
    await assertDom(
      `[...document.querySelectorAll('[data-slot="dialog-title"]')].some((e) => e.textContent.includes('Close workspace'))`,
      "confirm close dialog open",
      15_000,
    );
    await shot("32-confirm-close-dialog");
    await key("Escape", "Escape", 27);
    await waitFor(
      `document.querySelector('[data-slot="dialog-popup"]') === null`,
      "confirm close dialog closed",
      15_000,
    );
    await evaluate(`(async () => {
      const s = await import('/src/lib/settings.ts');
      s.setGeneralSettings({ confirmCloseWorkspace: false });
    })()`);

    // Split the focused pane, zoom, and unzoom via the "Pane actions"
    // dropdown (the topbar's dedicated icon buttons were folded into the
    // menu in #113). Assert against /api/session so a missed click cannot
    // pass as evidence.
    const sessionFacts = () =>
      evaluate(`fetch("/api/session").then(r=>r.json()).then(d=>{
        const s=d.snapshot;
        const layout=s.layouts.find(l=>l.tab_id===s.focused_tab_id)||s.layouts[0];
        return { panes: s.panes.length, tabPanes: s.panes.filter(p=>p.tab_id===(layout&&layout.tab_id)).length, zoomed: !!(layout&&layout.zoomed), tabs: s.tabs.length, workspaces: s.workspaces.length };
      })`);
    const paneMenuRun = async (itemText: string, expect: (f: any) => boolean, label: string) => {
      const before = await sessionFacts();
      await evaluate(`document.querySelector('[aria-label="Pane actions"]')?.click()`);
      await waitFor(
        `document.querySelectorAll('[data-slot="menu-item"]').length > 0`,
        "pane actions menu open",
        10_000,
      );
      const clicked = await evaluate(`(() => {
        const el = [...document.querySelectorAll('[data-slot="menu-item"]')]
          .find((b) => b.textContent.trim().startsWith(${JSON.stringify(itemText)}));
        el?.click();
        return !!el;
      })()`);
      // Poll the session until the mutation lands — a fixed sleep raced
      // herdr round-trips under load.
      const deadline = Date.now() + 15_000;
      let after: any = null;
      let ok = false;
      while (Date.now() < deadline) {
        after = await sessionFacts();
        ok = clicked === true && expect(after) && JSON.stringify(after) !== JSON.stringify(before);
        if (ok) break;
        await sleep(300);
      }
      console.log(`${label}: ${ok ? "OK" : "FAILED"}`, JSON.stringify(after));
      if (!ok) throw new Error(`state assertion failed for ${label}`);
    };
    await paneMenuRun("Split right", (f) => f.tabPanes >= 2, "pane split");
    await shot("13-pane-split-right");
    await paneMenuRun("Zoom", (f) => f.zoomed === true, "pane zoom");
    await shot("14-pane-zoomed");
    await paneMenuRun("Unzoom", (f) => f.zoomed === false, "pane unzoom");
    await shot("15-pane-unzoomed");

    // Appearance via the persisted setting + reload — GPUI matrix
    // order is light → dark → system (16/17/18).
    await evaluate(`localStorage.setItem("herdr-t3:appearance", "light")`);
    await send("Page.navigate", { url: BASE });
    // index.html ships class="dark" pre-hydration; theme.ts removes it only
    // after JS loads — poll for the class removal.
    await waitForAppReady();
    await assertDom(
      `!document.documentElement.classList.contains("dark")`,
      "light theme applied",
    );
    await shot("16-theme-light");
    await evaluate(`localStorage.setItem("herdr-t3:appearance", "dark")`);
    await send("Page.navigate", { url: BASE });
    await waitForAppReady();
    await assertDom(`document.documentElement.classList.contains("dark")`, "dark theme applied");
    await shot("17-theme-dark");
    await evaluate(`localStorage.setItem("herdr-t3:appearance", "system")`);
    await send("Page.navigate", { url: BASE });
    await waitForAppReady();
    await shot("18-theme-system");

    // Docked right panel — the shared-surface pair for GPUI
    // 28-right-panel-usage (GPUI renders the #806 placeholder body;
    // Electron renders the live Usage surface — container chrome is
    // the comparable layer, body delta is the #716 boundary).
    await paletteRun("usage");
    await assertDom(
      `document.querySelector('[aria-label="Hide panel"]') !== null`,
      "right panel open",
    );
    await shot("28-right-panel-usage");
    await click('[aria-label="Hide panel"]');
    await sleep(600);

    // Narrow viewport paired with GPUI 26-narrow-viewport: 680px is
    // below both the 768 shelf and 980 panel breakpoints (GPUI's
    // 640px window_min_size floors below Electron's earlier 480 leg;
    // 680 is the matched pair size).
    await send("Emulation.setDeviceMetricsOverride", {
      width: 680,
      height: 800,
      deviceScaleFactor: 2,
      mobile: false,
    });
    await waitFor(`window.innerWidth === 680`, "680px viewport applied", 10_000);
    await shot("26-narrow-viewport");
    // Matched pair for GPUI 29-narrow-sheet: at 680px (<768) the
    // sidebar leaves the dock for the offcanvas mobile sheet; the
    // toggle lives in AppShell's SidebarControl at this width.
    await click('[data-sidebar-control] button[aria-label="Toggle main sidebar"]');
    await assertDom(
      `(() => { const s = document.querySelector('[data-mobile="true"]'); return !!s && !s.hasAttribute('data-closed') && !s.hidden; })()`,
      "680px mobile sheet open",
    );
    await shot("29-narrow-sheet");
    // Close the sheet so the later 480px leg's toggle opens, not closes.
    await click('[data-sidebar-control] button[aria-label="Toggle main sidebar"]');
    await send("Emulation.setDeviceMetricsOverride", {
      width: 1440,
      height: 900,
      deviceScaleFactor: 2,
      mobile: false,
    });
    await waitFor(`window.innerWidth === 1440`, "viewport restored", 10_000);

    // Attention-toast pair for GPUI 24-notices-toast: push the same
    // notice through the real notices store. Vite serves the app
    // modules, so a dynamic import resolves the same module instance
    // the bridge diff uses; the lucide dep URL comes from the resource
    // timing entries (attention.ts's ArrowUpRightIcon).
    await evaluate(`(async () => {
      const lucideUrl = performance.getEntriesByType('resource')
        .map((e) => e.name).find((n) => n.includes('lucide-react'));
      const lucide = await import(lucideUrl);
      const n = await import('/src/shell/notices.ts');
      window.__captureNoticeId = n.pushNotice({
        kind: 'attention',
        status: 'blocked',
        agent: 'claude',
        title: 'Agent needs input',
        body: 'hoxay · workspace-a',
        context: 'workspace-a · local',
        action: { label: 'Open', icon: lucide.ArrowUpRightIcon, run: () => {} },
      });
    })()`);
    await waitFor(
      `[...document.querySelectorAll('[data-slot="toast-title"]')].some((e) => e.textContent.includes('Agent needs input'))`,
      "attention toast visible",
      15_000,
    );
    await shot("24-notices-toast");
    // Dismiss so the narrow-viewport legs below stay clean.
    await evaluate(`(async () => {
      const n = await import('/src/shell/notices.ts');
      for (const x of n.getNotices()) n.dismissNotice(x.id);
    })()`);
    await sleep(800);

    // Narrow viewport: mobile sidebar sheet (480px leg kept as
    // unpaired extra evidence — GPUI has no sheet-sidebar port).
    await send("Emulation.setDeviceMetricsOverride", {
      width: 480,
      height: 800,
      deviceScaleFactor: 2,
      mobile: true,
    });
    await waitFor(`window.innerWidth === 480`, "narrow viewport applied", 10_000);
    await shot("11-narrow");
    // On mobile the sidebar trigger lives in AppShell's SidebarControl
    // (data-slot is tooltip-trigger, not sidebar-trigger), and the sheet
    // stays mounted while closed — assert it is actually open.
    await click('[data-sidebar-control] button[aria-label="Toggle main sidebar"]');
    await assertDom(
      `(() => { const s = document.querySelector('[data-mobile="true"]'); return !!s && !s.hasAttribute('data-closed') && !s.hidden; })()`,
      "mobile sheet open",
    );
    await shot("12-narrow-sheet");
  } finally {
    chrome.kill();
  }
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
