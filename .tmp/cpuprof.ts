// CPU profile of the renderer boot via CDP Profiler domain.
const EXE = process.env.HOXAY_EXE!;
const PORT = Number(process.env.CDP_PORT ?? 9782);
const CWD = process.env.HOXAY_CWD;
const SOCKET = process.env.HERDR_SOCKET ?? "";
const proc = Bun.spawn([EXE, `--remote-debugging-port=${PORT}`, "."], {
  cwd: CWD,
  env: { ...process.env, HERDR_SOCKET: SOCKET, HERDR_T3_PROFILE: "dev", HERDR_T3_APP_SPAWN_MS: String(Date.now()) },
  stdout: "ignore", stderr: "ignore",
});
const sleep = (ms:number)=>new Promise(r=>setTimeout(r,ms));
let ws: WebSocket | null = null;
for (let i=0;i<240;i++){
  try{
    const list = await (await fetch(`http://127.0.0.1:${PORT}/json/list`)).json() as any[];
    const page = list.find(t=>t.type==="page" && t.webSocketDebuggerUrl && /index\.html|app\.asar/.test(t.url??""));
    if (page) { ws = new WebSocket(page.webSocketDebuggerUrl); break; }
  }catch{}
  await sleep(250);
}
if(!ws){console.log("no target");proc.kill();process.exit(1)}
await new Promise((res,rej)=>{ws!.onopen=res;ws!.onerror=rej});
let mid=0; const pending=new Map<number,(v:any)=>void>();
(ws as any).onmessage=(ev:any)=>{const m=JSON.parse(String(ev.data));if(m.id&&pending.has(m.id)){pending.get(m.id)!(m.result);pending.delete(m.id)}};
const send=(method:string,params:any={})=>{const id=++mid;(ws as any).send(JSON.stringify({id,method,params}));return new Promise(r=>pending.set(id,r))};
await send("Profiler.enable");
await send("Profiler.setSamplingInterval",{interval:200});
await send("Profiler.start");
await sleep(Number(process.env.PROF_MS ?? 12000));
const stop:any = await send("Profiler.stop");
const prof = stop?.profile;
if(!prof){console.log("no profile",JSON.stringify(stop).slice(0,300));proc.kill();process.exit(1)}
// aggregate self time by function+url
const nodes = new Map<number,any>();
for(const n of prof.nodes) nodes.set(n.id,n);
const self = new Map<string,number>();
const dt = prof.timeDeltas??[];
const samples = prof.samples??[];
for(let i=0;i<samples.length;i++){
  const n = nodes.get(samples[i]); if(!n) continue;
  const cf = n.callFrame??{};
  const key = `${cf.functionName||"(anon)"} @ ${(cf.url||"").split("/").pop()}:${cf.lineNumber}:${cf.columnNumber}`;
  self.set(key,(self.get(key)??0)+(dt[i]??0));
}
const total = [...self.values()].reduce((a,b)=>a+b,0);
console.log(`samples=${samples.length} totalMs~${(total/1000).toFixed(0)}`);
[...self.entries()].sort((a,b)=>b[1]-a[1]).slice(0,30).forEach(([k,v])=>console.log(`${(v/1000).toFixed(0).padStart(6)}ms ${((v/total)*100).toFixed(1)}% ${k}`));
proc.kill();process.exit(0);
