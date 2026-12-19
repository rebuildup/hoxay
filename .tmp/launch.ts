const proc = Bun.spawn([String.raw`C:\Users\rebui\work\hoxay-1081w\node_modules\electron\dist\electron.exe`, "--remote-debugging-port=9779", "."], {
  cwd: String.raw`C:\Users\rebui\work\hoxay-1081w`,
  env: { ...process.env, HERDR_SOCKET: String.raw`C:\Users\rebui\AppData\Roaming\herdr\sessions\ht3boot\herdr.sock`, HERDR_T3_PROFILE: "dev", HERDR_T3_APP_SPAWN_MS: String(Date.now()) },
  stdout: "ignore", stderr: "ignore",
});
console.log("pid", proc.pid);
await Bun.sleep(120000);
proc.kill();
