/*
 * Plugin-call warmup for the shell-matrix legs (#1015): the first
 * `plugin_call` against a github-installed plugin can race the lazy
 * checkout materialization (`plugin_exec_failed … No such file or
 * directory`), so whichever leg calls first eats the failure while the
 * other succeeds — a fabricated same-state diff. Run once after the
 * bridge is up, before any leg, and retry until the plugin answers so
 * both legs observe identical warm plugin state.
 *
 * Usage: bun scripts/warm_plugin_calls.ts <bridgePort> [plugin ...]
 */

const PORT = Number(process.argv[2] ?? "0");
const PLUGINS = process.argv.slice(3);
const TARGETS = PLUGINS.length > 0 ? PLUGINS : ["rebuildup.machines", "rebuildup.sessions"];
const DEADLINE_MS = 30_000;

if (!PORT) {
  console.error("usage: bun scripts/warm_plugin_calls.ts <bridgePort> [plugin ...]");
  process.exit(2);
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function attempt(plugin: string): Promise<boolean> {
  return await new Promise((resolve) => {
    const ws = new WebSocket(`ws://127.0.0.1:${PORT}/ws`);
    const timer = setTimeout(() => {
      try { ws.close(); } catch {}
      resolve(false);
    }, 15_000);
    ws.onopen = () => {
      ws.send(JSON.stringify({ type: "plugin_call", id: `warm-${plugin}`, plugin, command: "capability" }));
    };
    ws.onmessage = (ev) => {
      const frame = JSON.parse(String(ev.data)) as { type?: string; id?: string; ok?: boolean };
      if (frame.type === "rpc_result" && frame.id === `warm-${plugin}`) {
        clearTimeout(timer);
        try { ws.close(); } catch {}
        resolve(frame.ok === true);
      }
    };
    ws.onerror = () => {
      clearTimeout(timer);
      resolve(false);
    };
  });
}

const deadline = Date.now() + DEADLINE_MS;
for (const plugin of TARGETS) {
  for (;;) {
    if (await attempt(plugin)) {
      console.log(`warm: ${plugin} capability ok`);
      break;
    }
    if (Date.now() > deadline) {
      // Best-effort: a genuinely broken plugin install must not block
      // the matrix — both legs then observe the same failure state,
      // which is still a valid same-state comparison.
      console.error(`warm: ${plugin} capability did not succeed; continuing`);
      break;
    }
    await sleep(1000);
  }
}
