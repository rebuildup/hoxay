const EXE = process.env.HOXAY_EXE!;
const PORT = Number(process.env.CDP_PORT ?? 9787);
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
(ws as any).onmessage=(ev:any)=>{const m=JSON.parse(String(ev.data));if(m.id&&pending.has(m.id)){pending.get(m.id)!(m.result);pending.delete(m.id)}};
const send=(m:string,p:any={})=>{const id=++mid;(ws as any).send(JSON.stringify({id,method:m,params:p}));return new Promise(r=>pending.set(id,r))};
const ev=async(e:string)=>{const r:any=await send("Runtime.evaluate",{expression:e,awaitPromise:true,returnByValue:true});return r?.result?.value};
await send("Page.enable");
await send("Page.addScriptToEvaluateOnNewDocument",{source:`window.__lt=[];try{new PerformanceObserver(l=>{for(const e of l.getEntries()){window.__lt.push({s:Math.round(e.startTime),d:Math.round(e.duration),n:e.name,attr:(e.attribution||[]).map(a=>a.containerName||a.containerSrc||a.name||'?').join('|')})}}).observe({entryTypes:['longtask']})}catch(e){window.__ltErr=String(e)}`});
await send("Page.reload",{ignoreCache:false});
await sleep(14000);
console.log(JSON.stringify(await ev(`(()=>{const n=performance.getEntriesByType('navigation')[0]||{};const o={};for(const k of ['startTime','fetchStart','domainLookupStart','domainLookupEnd','connectStart','connectEnd','requestStart','responseStart','responseEnd','domInteractive','domContentLoadedEventStart','domContentLoadedEventEnd','loadEventStart','loadEventEnd','duration','type','redirectCount','workerStart','unloadEventStart','unloadEventEnd'])o[k]=n[k]===undefined?null:Math.round(n[k]*10)/10;return {nav:o,paint:performance.getEntriesByType('paint').map(p=>({n:p.name,t:Math.round(p.startTime)})),res:(performance.getEntriesByType('resource')||[]).map(r=>({n:r.name.split('/').pop(),s:Math.round(r.startTime),d:Math.round(r.duration)})).slice(0,20),lt:window.__lt,err:window.__ltErr}})()`),null,1));
proc.kill();process.exit(0);
