/*
 * Minimal Electron-leg capture for the #1015 L1b same-state comparison:
 * navigate the dev build (vite :5737 proxying the dev bridge), pin dark
 * appearance, wait for the app shell, capture one 1440x900 PNG.
 *
 * The bridge decides which herdr session is live — start it with
 * HERDR_SOCKET pointed at the same isolated session capture-cpui.sh
 * used (default UI_SESSION=ht3cpui).
 *
 * Usage: bun scripts/capture-electron-state.ts <out.png> [baseUrl]
 */
import { assertBridgeTargetIsolated } from "./verify-guard";

const OUT = process.argv[2] ?? "docs/design/evidence/electron-state.png";
const BASE = process.argv[3] ?? "http://localhost:5737/";
const CHROME =
  process.env.CHROME ??
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const PORT = Number(process.env.ELEC_CDP_PORT ?? 9334);
const SESSION = process.env.UI_SESSION ?? "ht3cpui";
// Scenario-matrix support (#1015 §2.6): ELEC_UI_STATE_JSON points at a
// `{"set": {key: rawItemString}, "remove": [key…]}` document applied
// to localStorage before the app loads (same keys the CPUI leg seeds
// into hoxay-cpui-ui-state.json — encodings differ per leg, see
// src/lib/localStorage.ts vs crates/ui-cpui/src/local_storage.rs).
// ELEC_VIEWPORT=WxH overrides the 1440x900 emulation (narrow legs);
// ELEC_SELECT_WORKSPACE=<label> clicks the matching sidebar row so the
// canvas lands on the same workspace the CPUI leg shows.
// ELEC_ACTION=<name> performs the canonical interaction the CPUI leg
// fires via `hoxay-cpui:capture-action` (#1015 §2.6 interaction legs) —
// a real DOM click on the same trigger, so both legs photograph the
// same open state.
const UI_STATE_JSON = process.env.ELEC_UI_STATE_JSON ?? "";
const ACTION = process.env.ELEC_ACTION ?? "";
const [VIEW_W, VIEW_H] = (process.env.ELEC_VIEWPORT ?? "1440x900")
  .split("x")
  .map((n) => Number(n));
const SELECT_WORKSPACE = process.env.ELEC_SELECT_WORKSPACE ?? "";

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function waitFor(expr: string, label: string, timeoutMs = 15_000) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const v = await evaluate(expr).catch(() => undefined);
    if (v) return v;
    if (Date.now() > deadline) throw new Error(`timeout waiting for ${label}`);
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
      "--user-data-dir=" +
        (process.env.HERDR_T3_CDP_PROFILE ?? `${process.env.HOME}/.cache/herdr-t3-cdp-state`),
      "about:blank",
    ],
    { stdout: "ignore", stderr: "pipe" },
  );
  for (let i = 0; i < 50; i++) {
    try {
      const res = await fetch(`http://127.0.0.1:${PORT}/json/list`);
      const targets = (await res.json()) as { type: string }[];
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

const proc = await launchChrome();
try {
  const targets = (await (
    await fetch(`http://127.0.0.1:${PORT}/json/list`)
  ).json()) as { type: string; webSocketDebuggerUrl: string }[];
  const page = targets.find((t) => t.type === "page")!;
  ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((r) => (ws.onopen = r));
  ws.onmessage = (ev) => {
    const msg = JSON.parse(String(ev.data)) as {
      id?: number;
      result?: unknown;
      error?: unknown;
    };
    if (msg.id && pending.has(msg.id)) {
      const p = pending.get(msg.id)!;
      pending.delete(msg.id);
      msg.error ? p.reject(msg.error) : p.resolve(msg.result);
    }
  };

  await send("Page.enable");
  await send("Runtime.enable");
  await send("Emulation.setDeviceMetricsOverride", {
    width: VIEW_W,
    height: VIEW_H,
    deviceScaleFactor: 2,
    mobile: false,
  });

  // Isolation guard: refuse to capture the maintainer's live session.
  await send("Page.navigate", { url: BASE });
  await waitFor(`document.readyState === "complete"`, "load");
  await assertBridgeTargetIsolated(BASE, {
    env: { ...process.env, UI_SESSION: SESSION },
  });

  // Pin dark appearance before first paint of the app shell, matching
  // the CPUI capture (Appearance::System on a dark desktop) and the
  // capture-evidence convention. Scenario UI state rides the same
  // pre-navigation localStorage write.
  const uiState = UI_STATE_JSON
    ? (await Bun.file(UI_STATE_JSON).json()) as {
        set?: Record<string, string>;
        remove?: string[];
      }
    : {};
  await evaluate(`(() => {
    localStorage.setItem("herdr-t3:appearance", "dark");
    const s = ${JSON.stringify(uiState.set ?? {})};
    for (const [k, v] of Object.entries(s)) localStorage.setItem(k, v);
    for (const k of ${JSON.stringify(uiState.remove ?? [])}) localStorage.removeItem(k);
    return true;
  })()`);
  // Reload must be a real navigation: Page.navigate to the identical
  // URL is a same-document nav in current Chrome — module state (and
  // the persisted UI stores read at module load) survives, so seeded
  // localStorage never reaches the app. A cache-busting query forces
  // a full reload.
  await send("Page.navigate", { url: `${BASE}?_r=${Date.now()}` });
  await waitFor(
    `!!document.querySelector("[data-workspace-id], nav, aside")`,
    "app shell",
  );
  // Wait for bridge data: sidebar workspace rows rendered.
  await waitFor(
    `document.body.innerText.includes("ui-")`,
    "workspace rows",
    20_000,
  );
  if (process.env.ELEC_DEBUG_STATE) {
    const early = await evaluate(`(() => ({
      key: localStorage.getItem("herdr-t3:context-card:v1"),
      nav: performance.getEntriesByType("navigation")[0]?.type,
      href: location.href,
    }))()`);
    console.log(`elec-diag-early: ${JSON.stringify(early)}`);
  }
  if (SELECT_WORKSPACE) {
    const clicked = await evaluate(`(() => {
      const label = ${JSON.stringify(SELECT_WORKSPACE)};
      const leaf = [...document.querySelectorAll("*")].find(
        (e) => e.children.length === 0 && e.textContent?.includes(label),
      );
      if (!leaf) return false;
      (leaf.closest("button,a,[role='button'],[data-workspace-id]") ?? leaf).click();
      return true;
    })()`);
    if (!clicked) throw new Error(`workspace row not found: ${SELECT_WORKSPACE}`);
    await sleep(800);
  }
  if (ACTION) {
    // Real DOM click on the canonical trigger — the CPUI leg fires the
    // identical open-state via its capture-action hook.
    const sel =
      ACTION === "pane-menu"
        ? `[aria-label="Pane actions"]`
        : ACTION === "panel-add"
          ? `[aria-label="Add panel surface"], [aria-label="Open a surface"]`
          : null;
    if (!sel) throw new Error(`unknown ELEC_ACTION: ${ACTION}`);
    const clicked = await evaluate(`(() => {
      const el = document.querySelector(${JSON.stringify(sel)});
      if (!el) return false;
      el.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
      el.dispatchEvent(new PointerEvent("pointerup", { bubbles: true }));
      el.click();
      return true;
    })()`);
    if (!clicked) throw new Error(`action target not found: ${ACTION} (${sel})`);
    await sleep(600);
  }
  await sleep(1200);

  // Diagnostic hook: report persisted card state + rendered card node so
  // seeded scenarios can distinguish "flag not applied" from "rendered
  // but invisible" without a manual CDP session.
  if (process.env.ELEC_DEBUG_STATE) {
    const diag = await evaluate(`(() => ({
      cardKey: localStorage.getItem("herdr-t3:context-card:v1"),
      cardNodes: document.querySelectorAll("[data-context-card]").length,
      cardAside: document.querySelectorAll('aside[aria-label="Context card"]').length,
    }))()`);
    console.log(`elec-diag: ${JSON.stringify(diag)}`);
  }

  await evaluate(
    `new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))`,
  );
  const res = (await send("Page.captureScreenshot", { format: "png" })) as {
    data: string;
  };
  await Bun.write(OUT, Buffer.from(res.data, "base64"));
  console.log(`captured ${OUT}`);
} finally {
  proc.kill();
}
