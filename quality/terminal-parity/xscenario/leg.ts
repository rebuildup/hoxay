import { readFileSync, statSync, unlinkSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

const [role, record, lease, watchdog, socket, server, seconds, ...args] = process.argv.slice(2) as
  [string, string, string, string, string, string, string, ...string[]];

function members(group: number): number[] {
  const probe = Bun.spawnSync(["ps", "-axo", "pid=,pgid=,stat="], { timeout: 2000 });
  if (!probe.success) throw new Error("process inspection failed");
  const table = probe.stdout.toString();
  return table.trim().split("\n").flatMap(row => {
    const [pid, pgid, state] = row.trim().split(/\s+/);
    return Number(pgid) === group && Number(pid) !== probe.pid && state && !state.startsWith("Z") ? [Number(pid)] : [];
  });
}

function lostOwner(): string | undefined {
  try {
    process.kill(Number(watchdog), 0);
    if (JSON.parse(readFileSync(lease, "utf8")).pid !== Number(watchdog)) return "lease lost";
  } catch {
    return "lease lost";
  }
  try {
    process.kill(Number(server), 0);
    if (!statSync(socket).isSocket() ||
        readFileSync(join(dirname(socket), ".hoxay-live-fixture"), "utf8").trim() !== server) {
      return "fixture lost";
    }
  } catch {
    return "fixture lost";
  }
}

async function supervise() {
  // The session leader outlives cargo, including when cargo exits before its
  // children. Only the leader ever signals the group, so its ID cannot be reused.
  const group = process.pid;
  if (!members(group).includes(group)) throw new Error("private process group unavailable");
  const limit = Math.min(Number(seconds), Number(process.env.UI_BUDGET_LEG ?? seconds));
  if (!Number.isFinite(limit) || limit <= 0) throw new Error("invalid leg budget");
  let reason = lostOwner();
  if (reason) throw new Error(reason);
  process.on("SIGTERM", () => { reason ??= "leg interrupted"; });
  const deadline = performance.now() + limit * 1000;
  const cargo = Bun.spawn(["cargo", ...args], { stdout: "inherit", stderr: "inherit" });
  try {
    while (performance.now() < deadline && cargo.exitCode === null && !cargo.signalCode) {
      await Bun.sleep(75);
      reason ??= process.ppid === 1 ? "runner lost" : lostOwner();
      if (reason) break;
    }
    reason ??= lostOwner();
    if (performance.now() >= deadline) reason ??= `leg exceeded ${limit}s deadline`;
    if (!reason && members(group).some(pid => pid !== group)) reason = "leg left descendants";
    if (!reason) return await cargo.exited;
  } catch (error) {
    reason = `group inspection failed: ${error}`;
  }
  console.error(`error: ${reason}`);
  try {
    process.kill(-group, "SIGTERM");
    await Bun.sleep(300);
    if (members(group).every(pid => pid === group)) return 1;
  } catch (error) {
    console.error(`error: group teardown failed: ${error}`);
  }
  process.kill(-group, "SIGKILL");
  return 1;
}

if (role === "leader") {
  process.exit(await supervise());
}
const leader = Bun.spawn([process.execPath, import.meta.path, "leader", ...process.argv.slice(3)], {
  detached: true, stdout: "inherit", stderr: "inherit",
});
writeFileSync(record, `${leader.pid}\n`, { flag: "wx" });
const rc = await leader.exited;
for (let attempt = 0; attempt < 20; attempt++) {
  if (!members(leader.pid).length) {
    unlinkSync(record);
    process.exit(leader.signalCode ? 1 : rc);
  }
  await Bun.sleep(100);
}
throw new Error("leg process group still running");
