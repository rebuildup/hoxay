// Dump the Electron sidebar's rendered text for canonical-parity diffing.
// Usage: HERDR_SOCKET=... bun scripts/dump-electron-sidebar.ts [baseUrl]
const PORT = 9333;
const BASE = process.argv[2] ?? "http://localhost:5737/";
const CHROME =
  process.env.CHROME_PATH ??
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function launchChrome() {
  const proc = Bun.spawn(
    [
      CHROME,
      "--headless=new",
      `--remote-debugging-port=${PORT}`,
      "--no-first-run",
      "--user-data-dir=" + `${process.env.HOME}/.cache/herdr-t3-cdp-state`,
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
  if (res.exceptionDetails)
    throw new Error(`evaluate failed: ${JSON.stringify(res.exceptionDetails)}`);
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
    const msg = JSON.parse(String(ev.data)) as { id?: number; result?: unknown; error?: unknown };
    if (msg.id && pending.has(msg.id)) {
      const p = pending.get(msg.id)!;
      pending.delete(msg.id);
      msg.error ? p.reject(msg.error) : p.resolve(msg.result);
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
  await evaluate(`localStorage.setItem("herdr-t3:appearance", "dark")`);
  // wait for sidebar content
  for (let i = 0; i < 60; i++) {
    const ok = await evaluate(
      `!!document.querySelector("[data-workspace-id], nav, aside")`,
    ).catch(() => false);
    if (ok) break;
    await sleep(250);
  }
  await sleep(1500);
  const text = await evaluate(`(() => {
    const sb = document.querySelector("aside, nav, [data-sidebar]") ?? document.body;
    return sb.innerText;
  })()`);
  console.log("=== SIDEBAR TEXT ===");
  console.log(String(text));
  console.log("=== END ===");
} finally {
  proc.kill();
}
