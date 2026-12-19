// Time dynamic import() of the app bundle inside a blank Electron page.
const EXE = process.env.HOXAY_EXE!;
const PORT = Number(process.env.CDP_PORT ?? 9788);
const APPDIR = process.env.MINAPP_DIR!;
const BUNDLE = process.env.BUNDLE_URL!;
const proc = Bun.spawn([EXE, `--remote-debugging-port=${PORT}`, APPDIR], {
  env: { ...process.env, HERDR_T3_PROFILE: "dev" },
  stdout: "ignore", stderr: "ignore",
});
const sleep=(ms:number)=>new Promise(r=>setTimeout(r,ms));
let ws: WebSocket|null=null;
for(let i=0;i<240;i++){
  try{
    const list=await(await fetch(`http://127.0.0.1:${PORT}/json/list`)).json() as any[];
    const page=list.find(t=>t.type==="page"&&t.webSocketDebuggerUrl);
    if(page){ws=new WebSocket(page.webSocketDebuggerUrl);break}
  }catch{}
  await sleep(250);
}
if(!ws){console.log("no target");proc.kill();process.exit(1)}
await new Promise((res,rej)=>{ws!.onopen=res;ws!.onerror=rej});
let mid=0;const pending=new Map<number,(v:any)=>void>();
(ws as any).onmessage=(ev:any)=>{const m=JSON.parse(String(ev.data));if(m.id&&pending.has(m.id)){pending.get(m.id)!(m.result);pending.delete(m.id)}};
const ev=async(e:string)=>{const r:any=await send2("Runtime.evaluate",{expression:e,awaitPromise:true,returnByValue:true});return r?.result?.value??JSON.stringify(r?.exceptionDetails??r)};
const send2=(m:string,p:any={})=>{const id=++mid;(ws as any).send(JSON.stringify({id,method:m,params:p}));return new Promise(r=>pending.set(id,r))};
await sleep(1000);
const expr=`(async()=>{const t=performance.now();let err=null;try{await import(${JSON.stringify(BUNDLE)})}catch(e){err=String(e).slice(0,120)}return JSON.stringify({ms:Math.round(performance.now()-t),err})})()`;
console.log(await ev(expr));
await sleep(9000);
console.log("LT:"+JSON.stringify(await ev("window.__lt||[]")));
proc.kill();process.exit(0);
