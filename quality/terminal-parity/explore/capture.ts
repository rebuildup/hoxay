#!/usr/bin/env bun
/**
 * Exploratory capture for the herdr TUI ⇄ hoxay comparison (issue #640).
 *
 * The scripted scenarios can only find the failures someone predicted.
 * This capture walks the probe list of `explore/PROTOCOL.md` against a
 * REAL client (packaged hoxay over CDP, or the herdr TUI in a pty) with
 * a real workload behind it (several workspaces, several panes, real
 * agent CLIs) and records what is *observable* — the visible text, the
 * DOM state, the server's own view, and screenshots.
 *
 * It records observations; it does NOT judge them. The judgement (the
 * finding, its severity and whether hoxay is worse) is made from these
 * observations and recorded in `findings.json`.
 *
 * Usage:
 *   bun quality/terminal-parity/explore/capture.ts --side gui --session NAME [--out DIR]
 *   bun quality/terminal-parity/explore/capture.ts --side tui --session NAME [--out DIR]
 */
import { mkdirSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { join } from "node:path";
import { CdpClient, clickSelector, insertText } from "../lib/drivers/cdp.ts";
import { TuiDriver } from "../lib/drivers/tui.ts";
import { guiText, pressChar } from "../lib/drivers/workflow.ts";

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

interface Observation {
  probe: string;
  area: string;
  side: "gui" | "tui";
  /** what was observed — facts, not verdicts */
  seen: string;
  /** extra structured detail */
  detail?: Record<string, unknown>;
  /** artifacts written next to the capture */
  artifacts?: { kind: string; path?: string; value?: string }[];
  /** the probe was not executed (honest: never silently 'no difference') */
  notExecuted?: string;
}

interface Capture {
  side: "gui" | "tui";
  session: string;
  startedAt: string;
  finishedAt: string;
  host: { loadavg: number[]; cpus: number };
  observations: Observation[];
}

function flag(args: string[], name: string): string | undefined {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : undefined;
}

function herdr(session: string, args: string[]): string {
  try {
    return execFileSync("herdr", ["--session", session, ...args], { encoding: "utf8" });
  } catch (e) {
    return `ERROR: ${(e as Error).message}`;
  }
}

/* ------------------------------------------------------------------ */
/* client abstraction                                                  */
/* ------------------------------------------------------------------ */

interface Client {
  side: "gui" | "tui";
  /** the text the user can see */
  text(): Promise<string>;
  /** a screenshot, when the client can produce one */
  shot?(name: string): Promise<string | undefined>;
  /** click a sidebar workspace row by id */
  selectWorkspace(id: string): Promise<void>;
  /** click an element by CSS selector */
  click?(selector: string): Promise<void>;
  /** type text into the focused surface */
  type(text: string): Promise<void>;
  /** press one character */
  press?(char: string): Promise<void>;
  /** the client's own observation surface, when it has one */
  observe?(): Promise<unknown>;
  close(): Promise<void>;
}

class GuiClient implements Client {
  side = "gui" as const;
  constructor(readonly cdp: CdpClient, private dir: string) {}

  async text(): Promise<string> {
    return guiText(this.cdp);
  }
  async shot(name: string): Promise<string | undefined> {
    const res = await this.cdp.send<{ data: string }>("Page.captureScreenshot", { format: "png" });
    const path = join(this.dir, `${name}.png`);
    writeFileSync(path, Buffer.from(res.data, "base64"));
    return path;
  }
  async selectWorkspace(id: string): Promise<void> {
    await clickSelector(this.cdp, `[data-sidebar-workspace="${id}"]`);
  }
  async click(selector: string): Promise<void> {
    await clickSelector(this.cdp, selector);
  }
  async type(text: string): Promise<void> {
    await insertText(this.cdp, text);
  }
  async press(char: string): Promise<void> {
    await pressChar(this.cdp, char);
  }
  async observe(): Promise<unknown> {
    return this.cdp.evaluate("window.__herdrT3Ui ? window.__herdrT3Ui.observe() : null");
  }
  async close(): Promise<void> {
    await this.cdp.close();
  }
}

class TuiClient implements Client {
  side = "tui" as const;
  constructor(private tui: TuiDriver) {}
  async text(): Promise<string> {
    return this.tui.screenText();
  }
  async selectWorkspace(_id: string): Promise<void> {
    // the TUI selects by visible label, not by server id — the goto
    // picker is the only id-free path, so the caller passes a label
    await this.tui.sendText("");
  }
  async type(text: string): Promise<void> {
    await this.tui.sendText(text);
  }
  async press(char: string): Promise<void> {
    await this.tui.sendText(char);
  }
  async close(): Promise<void> {
    await this.tui.quit();
  }
}

/* ------------------------------------------------------------------ */
/* probes                                                              */
/* ------------------------------------------------------------------ */

const STATE_WORDS = ["blocked", "working", "idle", "done", "attention"];

async function probeContext(client: Client, obs: Observation[]): Promise<void> {
  const text = await client.text();
  obs.push({
    probe: "P09",
    area: "情報視認性",
    side: client.side,
    seen: "クライアントの可視テキスト",
    detail: { text: text.slice(0, 4000) },
  });
}

async function probeAgentLegibility(client: Client, obs: Observation[]): Promise<void> {
  const text = await client.text();
  const lower = text.toLowerCase();
  const states = STATE_WORDS.filter((w) => lower.includes(w));
  obs.push({
    probe: "P10",
    area: "情報視認性",
    side: client.side,
    seen: states.length
      ? `状態の文字表現 found: ${states.join(", ")}`
      : "状態の文字表現が見つからない (色/icon のみの可能性)",
    detail: { states, sample: text.slice(0, 2500) },
  });
}

async function probeGitStatus(client: Client, obs: Observation[]): Promise<void> {
  if (client.side === "gui") {
    const git = await (client as GuiClient).cdp.evaluate<unknown>(
      `Array.from(document.querySelectorAll("[data-sidebar-workspace]")).map(e => e.innerText).join("\\n---\\n")`,
    );
    obs.push({
      probe: "P12",
      area: "情報視認性",
      side: client.side,
      seen: "workspace 行のテキスト (branch / dirty 表示の有無)",
      detail: { rows: git },
    });
  } else {
    const text = await client.text();
    obs.push({
      probe: "P12",
      area: "情報視認性",
      side: client.side,
      seen: "workspace 行のテキスト (branch / dirty 表示の有無)",
      detail: { sample: text.slice(0, 2000) },
    });
  }
}

async function probeMultiAgent(client: Client, obs: Observation[], session: string): Promise<void> {
  const text = await client.text();
  const listed = herdr(session, ["agent", "list"]);
  obs.push({
    probe: "P15",
    area: "エージェント管理",
    side: client.side,
    seen: "複数 agent の識別と状態提示",
    detail: { clientSample: text.slice(0, 3000), serverSample: listed.slice(0, 1500) },
  });
}

async function probeBlockedNotification(client: Client, obs: Observation[]): Promise<void> {
  if (client.side === "gui") {
    const toasts = await (client as GuiClient).cdp.evaluate<unknown>(
      `Array.from(document.querySelectorAll("[role=alert],[role=status],[data-slot=toast],.toast")).map(e => e.innerText)`,
    );
    obs.push({
      probe: "P11",
      area: "情報視認性",
      side: client.side,
      seen: "通知 (toast / alert) 要素の有無",
      detail: { toasts },
    });
  } else {
    const text = await client.text();
    obs.push({
      probe: "P11",
      area: "情報視認性",
      side: client.side,
      seen: "TUI 画面上の通知表現",
      detail: { sample: text.slice(0, 2000) },
    });
  }
}

async function probeDestructiveConfirm(client: Client, obs: Observation[], workspaceLabel: string): Promise<void> {
  const before = await client.text();
  if (client.side === "gui") {
    const cdp = (client as GuiClient).cdp;
    await cdp.evaluate(
      `(() => { const row = document.querySelector("[data-sidebar-workspace]"); if (!row) return false;
        const rect = row.getBoundingClientRect();
        window.__parityContext = { x: rect.x + rect.width - 8, y: rect.y + rect.height / 2 };
        return true; })()`,
    );
    const pos = await cdp.evaluate<{ x: number; y: number } | null>("window.__parityContext");
    if (pos) {
      await cdp.send("Input.dispatchMouseEvent", { type: "mousePressed", x: pos.x, y: pos.y, button: "right", clickCount: 1 });
      await cdp.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: pos.x, y: pos.y, button: "right", clickCount: 1 });
      await sleep(700);
    }
    const after = await client.text();
    obs.push({
      probe: "P28",
      area: "操作性",
      side: client.side,
      seen: after !== before ? "右クリックでメニューが開く (破壊操作の確認は未実行)" : "右クリックメニューが開かない",
      detail: { before: before.slice(0, 600), after: after.slice(0, 1200) },
    });
  } else {
    const text = await client.text();
    obs.push({
      probe: "P28",
      area: "操作性",
      side: client.side,
      seen: "TUI の破壊操作 (prefix+shift+d) 前の画面",
      detail: { sample: text.slice(0, 1500), label: workspaceLabel },
    });
  }
}

async function probeErrorSurface(client: Client, obs: Observation[], session: string): Promise<void> {
  // stop the server and watch what the client shows
  herdr(session, ["server", "stop"]);
  await sleep(4000);
  const text = await client.text();
  obs.push({
    probe: "P32",
    area: "信頼性",
    side: client.side,
    seen: "server 停止後にクライアントが見せる状態",
    detail: { sample: text.slice(0, 2500) },
  });
  // bring it back for the remaining probes
  const { spawn } = await import("node:child_process");
  const child = spawn("herdr", ["--session", session, "server"], { stdio: "ignore", detached: true });
  child.unref();
  await sleep(3000);
}

/* ------------------------------------------------------------------ */
/* main                                                                */
/* ------------------------------------------------------------------ */

async function main(): Promise<number> {
  const args = process.argv.slice(2);
  const side = (flag(args, "--side") ?? "gui") as "gui" | "tui";
  const session = flag(args, "--session") ?? `ht3parityexplore${side}`;
  const outDir = flag(args, "--out") ?? join("docs", "design", "evidence", "tui-parity", "explore");
  const shotDir = join(outDir, `shots-${side}`);
  mkdirSync(shotDir, { recursive: true });

  const startedAt = new Date().toISOString();
  const obs: Observation[] = [];

  let client: Client;
  if (side === "gui") {
    const port = Number(process.env.CDP_PORT ?? flag(args, "--cdp-port") ?? "0");
    if (!port) {
      console.error("the gui side needs --cdp-port (run via workflow.sh gui ...)");
      return 2;
    }
    const cdp = await CdpClient.connect({ port, callMs: 10_000, discoverMs: 30_000 });
    client = new GuiClient(cdp, shotDir);
  } else {
    client = new TuiClient(await TuiDriver.start({ session, rows: 40, cols: 120 }));
  }

  try {
    // wait until the client shows something
    const readyBy = Date.now() + 40_000;
    for (;;) {
      const text = await client.text();
      if (text.trim().length > 0) break;
      if (Date.now() > readyBy) break;
      await sleep(500);
    }
    await sleep(1500);

    const shot = await client.shot?.("01-overview");
    obs.push({
      probe: "P00",
      area: "全体",
      side,
      seen: "起動直後の全体",
      artifacts: shot ? [{ kind: "screenshot", path: shot }] : [],
    });

    await probeContext(client, obs);
    await probeAgentLegibility(client, obs);
    await probeGitStatus(client, obs);
    await probeMultiAgent(client, obs, session);
    await probeBlockedNotification(client, obs);

    const shot2 = await client.shot?.("02-agents");
    if (shot2) obs.push({ probe: "P15", area: "エージェント管理", side, seen: "agent 一覧の画面", artifacts: [{ kind: "screenshot", path: shot2 }] });

    await probeDestructiveConfirm(client, obs, "");
    await probeErrorSurface(client, obs, session);

    const shot3 = await client.shot?.("03-after-error");
    if (shot3) obs.push({ probe: "P32", area: "信頼性", side, seen: "server 停止後の画面", artifacts: [{ kind: "screenshot", path: shot3 }] });
  } finally {
    await client.close();
  }

  const capture: Capture = {
    side,
    session,
    startedAt,
    finishedAt: new Date().toISOString(),
    host: { loadavg: (await import("node:os")).loadavg(), cpus: (await import("node:os")).cpus().length },
    observations: obs,
  };
  mkdirSync(outDir, { recursive: true });
  const path = join(outDir, `capture-${side}.json`);
  writeFileSync(path, `${JSON.stringify(capture, null, 2)}\n`);
  console.log(`capture: ${path} (${obs.length} observations)`);
  return 0;
}

if (import.meta.main) {
  process.exit(await main());
}
