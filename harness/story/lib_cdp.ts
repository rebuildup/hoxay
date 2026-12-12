/**
 * Minimal CDP client for the story runner (issue #912). Same discipline
 * as scripts/evidence/capture.ts: headless Chrome over
 * --remote-debugging-port, Runtime.evaluate + Page.captureScreenshot +
 * Emulation.setDeviceMetricsOverride. Every wait is deadline-bounded.
 */

export interface CdpClient {
  evaluate(expression: string): Promise<unknown>;
  screenshot(): Promise<Buffer>;
  navigate(url: string): Promise<void>;
  setViewport(width: number, height: number, scale: number): Promise<void>;
  addInitScript(source: string): Promise<void>;
  close(): void;
}

const CHROME =
  process.env.CHROME_PATH ??
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

function sleep(ms: number) {
  return new Promise((r) => setTimeout(r, ms));
}

async function launchChrome(port: number, profileDir: string) {
  const proc = Bun.spawn(
    [
      CHROME,
      "--headless=new",
      `--remote-debugging-port=${port}`,
      "--no-first-run",
      "--hide-scrollbars",
      `--user-data-dir=${profileDir}`,
      "about:blank",
    ],
    { stdout: "ignore", stderr: "ignore" },
  );
  const deadline = Date.now() + 15_000;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(`http://127.0.0.1:${port}/json/list`);
      const targets = (await res.json()) as { type: string; webSocketDebuggerUrl?: string }[];
      const page = targets.find((t) => t.type === "page" && t.webSocketDebuggerUrl);
      if (page?.webSocketDebuggerUrl) return { proc, wsUrl: page.webSocketDebuggerUrl };
    } catch {}
    await sleep(200);
  }
  proc.kill();
  throw new Error("chrome devtools endpoint never came up");
}

export async function connectCdp(opts: {
  port: number;
  profileDir: string;
}): Promise<CdpClient> {
  const { proc, wsUrl } = await launchChrome(opts.port, opts.profileDir);
  const ws = new WebSocket(wsUrl);
  await new Promise<void>((res, rej) => {
    ws.onopen = () => res();
    ws.onerror = () => rej(new Error("cdp websocket failed"));
  });

  let seq = 0;
  const pending = new Map<number, { resolve: (v: unknown) => void; reject: (e: unknown) => void }>();
  ws.onmessage = (ev) => {
    const msg = JSON.parse(String(ev.data)) as {
      id?: number;
      result?: unknown;
      error?: { message: string };
    };
    if (msg.id !== undefined) {
      const p = pending.get(msg.id);
      if (p) {
        pending.delete(msg.id);
        if (msg.error) p.reject(new Error(msg.error.message));
        else p.resolve(msg.result);
      }
    }
  };

  const send = (method: string, params: Record<string, unknown> = {}) => {
    const id = ++seq;
    ws.send(JSON.stringify({ id, method, params }));
    return new Promise<unknown>((res, rej) => pending.set(id, { resolve: res, reject: rej }));
  };

  const evaluate = async (expression: string): Promise<unknown> => {
    const res = (await send("Runtime.evaluate", {
      expression,
      awaitPromise: true,
      returnByValue: true,
    })) as { result?: { value?: unknown }; exceptionDetails?: unknown };
    if (res.exceptionDetails) {
      throw new Error(`evaluate failed: ${JSON.stringify(res.exceptionDetails)}`);
    }
    return res.result?.value;
  };

  const client: CdpClient = {
    evaluate,
    async screenshot() {
      // Two rAFs so the compositor presents painted frames first.
      await evaluate(
        `new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))`,
      );
      const res = (await send("Page.captureScreenshot", { format: "png" })) as {
        data: string;
      };
      return Buffer.from(res.data, "base64");
    },
    async navigate(url: string) {
      await send("Page.navigate", { url });
    },
    async setViewport(width: number, height: number, scale: number) {
      await send("Emulation.setDeviceMetricsOverride", {
        width,
        height,
        deviceScaleFactor: scale,
        mobile: false,
      });
    },
    async addInitScript(source: string) {
      await send("Page.addScriptToEvaluateOnNewDocument", { source });
    },
    close() {
      try {
        ws.close();
      } catch {}
      proc.kill();
    },
  };

  await send("Page.enable");
  await send("Runtime.enable");
  return client;
}

export async function waitFor(
  probe: () => Promise<boolean>,
  timeoutMs: number,
  label: string,
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await probe()) return;
    await sleep(150);
  }
  throw new Error(`timed out waiting for ${label} (${timeoutMs}ms)`);
}
