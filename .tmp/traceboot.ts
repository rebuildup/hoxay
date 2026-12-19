// Chrome trace of renderer boot: collect devtools.timeline + v8 + blink events.
const EXE = process.env.HOXAY_EXE!;
const PORT = Number(process.env.CDP_PORT ?? 9795);
const proc = Bun.spawn([EXE, `--remote-debugging-port=${PORT}`, "."], {
  cwd: process.env.HOXAY_CWD,
  env: { ...process.env, HERDR_SOCKET: process.env.HERDR_SOCKET ?? "", HERDR_T3_PROFILE: "dev", HERDR_T3_APP_SPAWN_MS: String(Date.now()) },
  stdout: "ignore", stderr: "ignore",
});
const sleep=(ms:number)=>new Promise(r=>setTimeout(r,ms));
let ws: WebSocket|null=null;
for(let i=0;i<240;i++){
  try{
    const list=await(await fetch(`http://127.0.0.1:${PORT}/json/list`)).json() as any[];
    const page=list.find(t=>t.type==="page"&&t.webSocketDebuggerUrl&&/index\.html|app\.asar/.test(t.url??""));
    if(page){ws=new WebSocket(page.webSocketDebuggerUrl);break}
  }catch{}
  await sleep(250);
}
if(!ws){console.log("no target");proc.kill();process.exit(1)}
await new Promise((res,rej)=>{ws!.onopen=res;ws!.onerror=rej});
let mid=0;const pending=new Map<number,(v:any)=>void>();
const chunks:any[]=[];
(ws as any).onmessage=(ev:any)=>{
  const m=JSON.parse(String(ev.data));
  if(m.id&&pending.has(m.id)){pending.get(m.id)!(m.result);pending.delete(m.id)}
  else if(m.method==="Tracing.dataCollected") chunks.push(...(m.params?.value??[]));
};
const send=(m:string,p:any={})=>{const id=++mid;(ws as any).send(JSON.stringify({id,method:m,params:p}));return new Promise(r=>pending.set(id,r))};
await send("Tracing.start",{categories:"disabled-by-default-devtools.timeline,disabled-by-default-devtools.timeline.frame,blink.user_timing,v8.execute,disabled-by-default-v8.cpu_profiler",options:"sampling-frequency=1000"});
await sleep(Number(process.env.TRACE_MS ?? 9000));
await send("Tracing.end");
await sleep(1500);
await Bun.write(process.env.TRACE_OUT ?? "trace.json", JSON.stringify({traceEvents:chunks}));
console.log(`events=${chunks.length} -> ${process.env.TRACE_OUT ?? "trace.json"}`);
proc.kill();process.exit(0);
