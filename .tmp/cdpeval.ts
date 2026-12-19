const PORT = Number(process.env.CDP_PORT ?? 9778);
const list = await (await fetch(`http://127.0.0.1:${PORT}/json/list`)).json() as any[];
const page = list.find((t) => t.type === "page" && t.webSocketDebuggerUrl);
if (!page) { console.log("no page"); process.exit(1); }
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });
let mid = 0; const pending = new Map<number, (v:any)=>void>();
ws.onmessage = (ev) => { const m = JSON.parse(String(ev.data)); if (m.id && pending.has(m.id)) { pending.get(m.id)!(m.result); pending.delete(m.id); } };
function ev(expr: string) {
  const id = ++mid;
  ws.send(JSON.stringify({ id, method: "Runtime.evaluate", params: { expression: expr, awaitPromise: true, returnByValue: true } }));
  return new Promise((res) => pending.set(id, res));
}
const exprs = [
  "JSON.stringify({ui: typeof window.__herdrT3Ui, diag: typeof window.__herdrT3Diag, rs: document.readyState, scripts: document.scripts.length, rootKids: document.getElementById('root')?.childElementCount ?? -1, bodyLen: document.body?.innerHTML.length ?? -1, href: location.href})",
  "JSON.stringify(performance.getEntriesByType('resource').slice(-8).map(r=>r.name.split('/').pop()+':'+(r.responseEnd|0)))",
];
for (const e of exprs) {
  const r: any = await ev(e);
  console.log(e.slice(0,40), "=>", r?.result?.value ?? JSON.stringify(r?.exceptionDetails ?? r));
}
process.exit(0);
