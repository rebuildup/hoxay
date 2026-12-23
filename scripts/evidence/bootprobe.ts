// Renderer boot timeline probe for the packaged app (#1083 follow-up).
// Spawns the app with CDP, then polls __herdrT3Diag.dump() + the
// operable probe every ~250ms and writes a JSONL timeline.
// Env: HOXAY_EXE, CDP_PORT, HERDR_SOCKET, BOOTPROBE_OUT, PROFILE.
const EXE =
  process.env.HOXAY_EXE ??
  `${process.env.LOCALAPPDATA ?? "%LOCALAPPDATA%"}\\Programs\\hoxay\\hoxay.exe`;
const PORT = Number(process.env.CDP_PORT ?? 9777);
const SOCKET =
  process.env.HERDR_SOCKET ??
  `${process.env.APPDATA ?? "%APPDATA%"}\\herdr\\sessions\\ht3boot\\herdr.sock`;
const OUT = process.env.BOOTPROBE_OUT ?? "bootprobe.jsonl";

const spawnMs = Date.now();
const proc = Bun.spawn(
  [
    EXE,
    `--remote-debugging-port=${PORT}`,
    ...(process.env.HOXAY_ARGS ? process.env.HOXAY_ARGS.split(" ") : []),
  ],
  {
    cwd: process.env.HOXAY_CWD,
    env: {
      ...process.env,
      HERDR_SOCKET: SOCKET,
      HERDR_T3_PROFILE: process.env.HOXAY_PROFILE ?? "dev",
      HERDR_T3_APP_SPAWN_MS: String(spawnMs),
    },
    stdout: "ignore",
    stderr: "ignore",
  },
);

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function pageWs(): Promise<string> {
  for (let i = 0; i < 240; i++) {
    try {
      const list = (await (await fetch(`http://127.0.0.1:${PORT}/json/list`)).json()) as any[];
      // Electron briefly exposes a placeholder page target before the app
      // window navigates; only the index.html target carries the renderer.
      const page = list.find(
        (t) =>
          t.type === "page" &&
          t.webSocketDebuggerUrl &&
          /index\.html|app\.asar/.test(t.url ?? ""),
      );
      if (page) return page.webSocketDebuggerUrl;
    } catch {}
    await sleep(250);
  }
  throw new Error("no CDP page target");
}

const ws = new WebSocket(await pageWs());
await new Promise((res, rej) => {
  ws.onopen = res;
  ws.onerror = rej;
});
let mid = 0;
const pending = new Map<number, (v: any) => void>();
ws.onmessage = (ev) => {
  const m = JSON.parse(String(ev.data));
  if (m.id && pending.has(m.id)) {
    pending.get(m.id)!(m.result);
    pending.delete(m.id);
  }
};
function evaluate(expr: string): Promise<any> {
  const id = ++mid;
  ws.send(JSON.stringify({
    id,
    method: "Runtime.evaluate",
    params: { expression: expr, awaitPromise: true, returnByValue: true },
  }));
  return new Promise((res) => pending.set(id, res));
}

const SKIP_OBSERVE = process.env.BOOTPROBE_SKIP_OBSERVE === "1";
const PROBE = `(async()=>{
  const d = window.__herdrT3Diag?.dump?.() ?? null;
  let obs = "skipped";
  if (${!SKIP_OBSERVE}) {
    try {
      const s = await window.__herdrT3Ui?.observe?.();
      obs = s && typeof s === "object" ? "ok:" + (s.route ?? "?") : "bad";
    } catch (e) { obs = "err:" + String(e).slice(0, 60); }
  }
  const pend = (d?.pendingRpcs ?? []).map(p => ({ m: p.method, mc: p.machine, age: p.ageMs }));
  return JSON.stringify({
    t: Date.now(), perf: Math.round(performance.now()), rs: document.readyState, obs,
    navAge: d?.lastNavigate?.ageMs ?? null, navHash: d?.lastNavigate?.hash ?? null,
    bfAge: d?.lastBridgeFrame?.ageMs ?? null, spAge: d?.lastSnapshotPush?.ageMs ?? null,
    spMachine: d?.lastSnapshotPush?.machine ?? null, rpcResAge: d?.lastRpcResultAgeMs,
    pend, lag: d?.eventLoopLagMs, frames: d?.bridgeFrameCounts,
    ev: (d?.events ?? []).slice(-10).map(e => ({ t: e.t - ${spawnMs}, k: e.kind })),
  });
})()`;

const RESOURCE = `JSON.stringify((performance.getEntriesByType('resource')||[]).map(e=>({n:e.name.split('/').pop().slice(0,60),s:Math.round(e.startTime),d:Math.round(e.duration)})))`;

const lines: string[] = [];
const deadline = Date.now() + 45000;
let operableAt: number | null = null;
while (Date.now() < deadline) {
  const r = await evaluate(PROBE).catch((e) => ({ exceptionDetails: { text: String(e) } }));
  const val = r?.result?.value;
  if (typeof val === "string") {
    lines.push(val);
    try {
      const o = JSON.parse(val);
      if (o.obs === "ok" || (typeof o.obs === "string" && o.obs.startsWith("ok:"))) {
        if (operableAt === null) operableAt = o.t - spawnMs;
        if (o.t - spawnMs > (operableAt ?? 0) + 4000) break;
      }
    } catch {}
  } else {
    lines.push(JSON.stringify({ t: Date.now() - spawnMs, evalError: JSON.stringify(r).slice(0, 200) }));
  }
  await sleep(250);
}
// resource timing once at the end
const rr = await evaluate(RESOURCE).catch(() => null);
lines.push(JSON.stringify({ t: Date.now() - spawnMs, resources: rr?.result?.value ? JSON.parse(rr.result.value) : null }));

await Bun.write(OUT, lines.join("\n") + "\n");
console.log(`operableAt=${operableAt}ms lines=${lines.length} -> ${OUT}`);
ws.close();
proc.kill();
process.exit(0);

export {};
