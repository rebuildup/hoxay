// Measure renderer boot with localStorage stubbed via init script + reload.
const EXE = process.env.HOXAY_EXE!;
const PORT = Number(process.env.CDP_PORT ?? 9785);
const SOCKET = process.env.HERDR_SOCKET ?? "";
const proc = Bun.spawn([EXE, `--remote-debugging-port=${PORT}`, "."], {
  cwd: process.env.HOXAY_CWD,
  env: { ...process.env, HERDR_SOCKET: SOCKET, HERDR_T3_PROFILE: "dev", HERDR_T3_APP_SPAWN_MS: String(Date.now()) },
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
const send=(method:string,params:any={})=>{const id=++mid;(ws as any).send(JSON.stringify({id,method,params}));return new Promise(r=>pending.set(id,r))};
const ev=async(expr:string)=>{const r:any=await send("Runtime.evaluate",{expression:expr,awaitPromise:true,returnByValue:true});return r?.result?.value};
await send("Page.enable");
await send("Page.addScriptToEvaluateOnNewDocument",{source:`window.__stub=1;window.__lsCalls=0;Storage.prototype.getItem=function(){window.__lsCalls++;return null};Storage.prototype.setItem=function(){};Storage.prototype.removeItem=function(){};`});
const t0=Date.now();
await send("Page.reload",{ignoreCache:false});
let okAt=-1;
for(let i=0;i<240;i++){
  const v=await ev(`(async()=>{try{const s=await window.__herdrT3Ui?.observe?.();return s&&typeof s==='object'?'ok':'bad'}catch(e){return 'err'}})()`);
  if(v==='ok'){okAt=Date.now()-t0;break}
  await sleep(250);
}
console.log(`reload->observeOk=${okAt}ms stub=${await ev("window.__stub??0")} lsCalls=${await ev("window.__lsCalls??-1")}`);
proc.kill();process.exit(0);
