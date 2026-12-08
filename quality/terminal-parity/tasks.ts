/**
 * The workload corpus of the herdr TUI ⇄ hoxay comparison (issue #640).
 *
 * Every task is a *development situation*, not a method call: edit a
 * file in a real editor, read back through the scrollback, watch several
 * agents, answer a blocked agent, move between workspaces, restart the
 * client. Both clients must reach the same observable outcome; the
 * interaction itself is written per client because a pty-driven TUI and
 * a Chromium-rendered GUI genuinely differ.
 *
 * What the corpus deliberately does NOT do:
 *
 *   - count RPC methods or key bindings (the previous version did; that
 *     describes the implementation, not the experience),
 *   - assert on the client's own rendering as proof of state. The
 *     server is the source of truth; a client that renders a lie fails
 *     even when its own screen looks right (AGENTS.md §3).
 *
 * Assertion channels differ per side on purpose and are recorded in the
 * evidence, so a reader can see *what* was observed, not just that
 * something passed.
 */
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import {
  wheelUpGui,
  wheelUpTui,
  type WorkflowCtx,
  type WorkflowTask,
} from "./lib/drivers/workflow.ts";
import {
  focusPaneGui,
  focusPaneTui,
  gotoTuiQuery,
  openWorkspaceGui,
} from "./lib/drivers/client.ts";
import { TuiDriver } from "./lib/drivers/tui.ts";
import { terminalSelector } from "./lib/drivers/hoxay.ts";

/* ------------------------------------------------------------------ */
/* fixture                                                             */
/* ------------------------------------------------------------------ */

/**
 * The on-screen shapes a blocked agent legitimately waits on. This is
 * deliberately a *prompt detector*, not a state guess: herdr's
 * `agent_status` lags the pane (a CLI asking a question can still be
 * reported `idle`), and each agent CLI words its gates differently —
 * claude's workspace trust check and hooks review, codex's hooks
 * review, the generic sign-in screens. Every alternative below was
 * observed on a real pane; adding a shape means it was seen, not
 * guessed.
 */
const AWAITING_PROMPT =
  /Quick safety check|trust this folder|trust the contents|Hooks need review|Trust all and continue|Sign in|Log in|Welcome to/i;

/** Recent pane output — the same window the verify step judges. */
function paneTail(ctx: WorkflowCtx, paneId: string, lines = 60): string {
  try {
    return ctx.herdr(["pane", "read", paneId, "--source", "recent", "--lines", String(lines)]);
  } catch {
    return "";
  }
}

/**
 * Whether the pane is showing a prompt the agent is waiting on. The
 * visible screen is the signal: `recent` carries scrollback, where a
 * dismissed dialog's text would keep answering "yes" forever.
 */
function paneAwaitingAnswer(ctx: WorkflowCtx, paneId: string): boolean {
  try {
    return AWAITING_PROMPT.test(
      ctx.herdr(["pane", "read", paneId, "--source", "visible", "--lines", "80"]),
    );
  } catch {
    return AWAITING_PROMPT.test(paneTail(ctx, paneId));
  }
}

/**
 * Highlighted picker options that must never be confirmed blindly. The
 * trust gate defaults to "No, exit" and the hooks review to "Review
 * hooks" / "Continue without trusting" — a swallowed ArrowDown followed
 * by Enter picks exactly these and kills or derails the agent (F-009).
 */
const REJECT_OPTION =
  /\b(no|exit|cancel|decline|skip|deny|reject|later)\b|without trusting|review hooks/i;

/**
 * The option a picker has highlighted, or null when the visible screen
 * carries no selection marker (a plain prompt, a text field, an agent
 * mid-turn). Only `visible` is read: `recent` keeps dismissed dialogs
 * in scrollback forever and would report a stale selection.
 */
function selectedOption(ctx: WorkflowCtx, paneId: string): string | null {
  try {
    const screen = ctx.herdr([
      "pane",
      "read",
      paneId,
      "--source",
      "visible",
      "--lines",
      "80",
    ]);
    const lines = screen.split("\n");
    for (let i = lines.length - 1; i >= 0; i--) {
      const line = lines[i];
      if (line && /[❯›]/.test(line)) return line.trim();
    }
  } catch {
    // An unreadable pane has no selection to distrust.
  }
  return null;
}

export interface WorkflowFixture {
  tmpDir: string;
  editFile: string;
  /** workspace key → pane ids */
  panes: Record<string, string>;
  /** workspace key → the label the client shows */
  labels: Record<string, string>;
  /** workspace key → workspace id */
  workspaces: Record<string, string>;
  agents: { label: string; state: string; paneId: string; awaiting: boolean }[];
}


/**
 * Build the session both legs see: an editor pane, a scrollback pane
 * and a three-agent workspace. Runs **before** the client attaches —
 * a pane the client owns cannot be driven with `pane run` afterwards.
 */
export async function seedWorkflowFixture(ctx: WorkflowCtx): Promise<WorkflowFixture> {
  const tmpDir = join(ctx.tmpDir, `fixture-${Date.now()}`);
  mkdirSync(tmpDir, { recursive: true });
  const editFile = join(tmpDir, "target.txt");
  // A herdr session is persistent and its agent names are global, so a
  // re-run must not reuse labels: the goto picker would offer the
  // previous run's workspace first, and `agent start` would refuse the
  // name outright.
  const runId = Date.now().toString(36).slice(-5);
  const labels = {
    "wf-edit": `wf-edit-${runId}`,
    "wf-scroll": `wf-scroll-${runId}`,
    "wf-agents": `wf-agents-${runId}`,
  };

  // A workspace with one pane each; the tab/pane ids come back from the
  // server, never from a guess.
  const editWs = ctx.herdrJson<{ result?: { workspace?: { workspace_id?: string } } }>([
    "workspace",
    "create",
    "--label",
    labels["wf-edit"],
  ]);
  const editWorkspaceId = editWs.result?.workspace?.workspace_id ?? "";

  const scrollWs = ctx.herdrJson<{ result?: { workspace?: { workspace_id?: string } } }>([
    "workspace",
    "create",
    "--label",
    labels["wf-scroll"],
  ]);
  const scrollWorkspaceId = scrollWs.result?.workspace?.workspace_id ?? "";

  const agentsWs = ctx.herdrJson<{ result?: { workspace?: { workspace_id?: string } } }>([
    "workspace",
    "create",
    "--label",
    labels["wf-agents"],
  ]);
  const agentsWorkspaceId = agentsWs.result?.workspace?.workspace_id ?? "";

  const panes: Record<string, string> = {};
  const paneOf = (workspaceId: string): string => {
    const listed = ctx.herdrJson<{
      result?: { panes?: { pane_id?: string; workspace_id?: string }[] };
    }>(["pane", "list", "--workspace", workspaceId]);
    const pane = (listed.result?.panes ?? []).find((p) => p.workspace_id === workspaceId);
    return pane?.pane_id ?? "";
  };

  panes["wf-edit"] = paneOf(editWorkspaceId);
  panes["wf-scroll"] = paneOf(scrollWorkspaceId);
  panes["wf-agents"] = paneOf(agentsWorkspaceId);

  // Two more panes in the agent workspace, so the agents live in a
  // multi-pane layout like a real session.
  for (const direction of ["right", "down"] as const) {
    ctx.herdr(["pane", "split", panes["wf-agents"], "--direction", direction]);
  }
  const agentPanes = ctx.herdrJson<{
    result?: { panes?: { pane_id?: string; workspace_id?: string }[] };
  }>(["pane", "list", "--workspace", agentsWorkspaceId]);
  const ordered = (agentPanes.result?.panes ?? [])
    .filter((p) => p.workspace_id === agentsWorkspaceId)
    .map((p) => p.pane_id ?? "")
    .filter(Boolean);
  panes["wf-agents-2"] = ordered[1] ?? "";
  panes["wf-agents-3"] = ordered[2] ?? "";

  // Real content: the editor pane runs Neovim on a seeded file (the
  // editor task drives it through the client), and the scrollback pane
  // produces numbered rows with a marker at the TOP of the buffer.
  // `pane run` types a command line into the pane's shell — `sh` on
  // Unix, PowerShell on Windows (issue #1089) — so the commands are
  // selected per platform like the scrollback fixture does.
  const isWindows = process.platform === "win32";
  ctx.herdr([
    "pane",
    "run",
    panes["wf-edit"],
    isWindows
      ? // PowerShell has no `exec`, but a native exe already runs in the
        // foreground; `Set-Content` reproduces `printf "seed\n" > file`.
        `Set-Content -LiteralPath '${editFile}' -Value "seed\`n" -NoNewline -Encoding ascii; nvim -u NONE '${editFile}'`
      : `sh -c 'printf "seed\\n" > ${editFile}; exec nvim -u NONE ${editFile}'`,
  ]);
  // Neovim asks the pane's pty for the background colour; a herdr pane
  // does not answer that query, so nvim starts with a warning and waits
  // for a keypress. The fixture clears it before the client attaches,
  // so both clients meet the same editor.
  await new Promise((r) => setTimeout(r, 2500));
  ctx.herdr(["pane", "send-keys", panes["wf-edit"], "Enter"]);
  ctx.herdr([
    "pane",
    "run",
    panes["wf-scroll"],
    isWindows
      ? // PowerShell: `1..800` is the range operator; the bare string
        // emits TOP-MARKER like `echo` does.
        `"TOP-MARKER"; 1..800 | ForEach-Object { "SCROLL-$_" }`
      : `sh -c 'echo TOP-MARKER; i=1; while [ $i -le 800 ]; do echo SCROLL-$i; i=$((i+1)); done'`,
  ]);

  // Real agents, started through herdr's own entry point
  // (`herdr agent start`). A hand-written `pane report-agent` is *not*
  // enough: the server accepts the report and then surfaces no agent at
  // all, so the clients would be compared against an empty agent list.
  // These agents are real CLI processes in real panes — they start,
  // reach a question and wait, which is exactly the multi-agent
  // situation the comparison is about.
  const agentPlan = [
    { name: `alpha-${runId}`, kind: "claude", paneId: panes["wf-agents"] },
    { name: `beta-${runId}`, kind: "claude", paneId: panes["wf-agents-2"] },
    { name: `gamma-${runId}`, kind: "codex", paneId: panes["wf-agents-3"] },
  ];
  const agents: { label: string; state: string; paneId: string; awaiting: boolean }[] = [];
  for (const plan of agentPlan) {
    if (!plan.paneId) continue;
    // `agent start` exits non-zero when the agent is still blocked
    // during startup (`agent_not_ready`) — but herdr has already
    // registered the agent, and a blocked-during-startup agent is
    // exactly the situation this corpus exists to exercise. The
    // `agent list` lookup below is the authority: if the server does
    // not report an agent on the pane, it is excluded either way.
    try {
      ctx.herdr([
        "agent",
        "start",
        plan.name,
        "--kind",
        plan.kind,
        "--pane",
        plan.paneId,
        "--timeout",
        "45000",
      ]);
    } catch (e) {
      ctx.log(`agent start ${plan.name} exited non-zero: ${(e as Error).message}`);
    }
    // Registration can lag a non-zero `agent start` (the launch is
    // still in flight), so the list is polled briefly before giving up.
    let found:
      | { name?: string; agent_status?: string; pane_id?: string }
      | undefined;
    const listedBy = Date.now() + 10_000;
    for (;;) {
      const listed = ctx.herdrJson<{
        result?: { agents?: { name?: string; agent_status?: string; pane_id?: string }[] };
      }>(["agent", "list"]);
      found = (listed.result?.agents ?? []).find((a) => a.pane_id === plan.paneId);
      if (found || Date.now() > listedBy) break;
      await new Promise((r) => setTimeout(r, 700));
    }
    if (!found) {
      // The agent process started but the server does not know it as an
      // agent (detection depends on the agent's own integration). It is
      // not part of the comparison: no client can show what the server
      // does not report.
      ctx.log(`agent ${plan.name} is not reported by the server — excluded from the corpus`);
      continue;
    }
    // The server's state is not the only signal: a CLI that asks a
    // question is waiting even while the server still calls it idle.
    // The question takes a moment to appear, so the pane is polled.
    let awaiting = false;
    const waitingBy = Date.now() + 25_000;
    for (;;) {
      awaiting = paneAwaitingAnswer(ctx, plan.paneId);
      if (awaiting || Date.now() > waitingBy) break;
      await new Promise((r) => setTimeout(r, 700));
    }
    agents.push({
      label: found.name ?? plan.name,
      state: found.agent_status ?? "unknown",
      paneId: plan.paneId,
      awaiting,
    });
  }

  // Let the shells settle before a client attaches.
  await new Promise((r) => setTimeout(r, 1500));

  return {
    tmpDir,
    editFile,
    panes,
    labels,
    workspaces: {
      "wf-edit": editWorkspaceId,
      "wf-scroll": scrollWorkspaceId,
      "wf-agents": agentsWorkspaceId,
    },
    agents,
  };
}

/* ------------------------------------------------------------------ */
/* shared helpers                                                      */
/* ------------------------------------------------------------------ */

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** The pane the herdr server currently considers focused. */
/** Send a prefix chord to the TUI, staged: ctrl+b and the key go in
 *  separate writes — a chord inside one write is not reliably parsed
 *  as a binding (verified empirically against herdr 0.9.5). The chord
 *  is retried once when the screen does not change: the first chord
 *  after attach/click is occasionally swallowed whole. */

/** One fixture agent with its state re-read from the server *now*. */
interface LiveAgent {
  label: string;
  paneId: string;
  /** `agent_status` from `agent list`, falling back to the seed-time value. */
  state: string;
  /** The pane is showing a prompt right now (not the seed-time guess). */
  awaiting: boolean;
}

/**
 * The fixture agents with live state. `agent_status` and the on-screen
 * prompt both move after seeding — an agent that was `idle` at seed
 * can be blocked by the time the task runs, and vice versa — so the
 * prompt task re-reads both instead of trusting the fixture snapshot.
 */
function liveAgents(ctx: WorkflowCtx, deps: TaskDeps): LiveAgent[] {
  const statuses = new Map<string, string>();
  try {
    const listed = ctx.herdrJson<{
      result?: { agents?: { pane_id?: string; agent_status?: string }[] };
    }>(["agent", "list"]);
    for (const a of listed.result?.agents ?? []) {
      if (a.pane_id) statuses.set(a.pane_id, a.agent_status ?? "");
    }
  } catch {
    // `agent list` unavailable — the seed-time states still apply.
  }
  return deps.fixture.agents.map((a) => ({
    label: a.label,
    paneId: a.paneId,
    state: statuses.get(a.paneId) || a.state,
    awaiting: paneAwaitingAnswer(ctx, a.paneId),
  }));
}

/** The agent that is waiting for an answer right now, if there is one. */
function awaitingAgent(ctx: WorkflowCtx, deps: TaskDeps): LiveAgent | null {
  const agents = liveAgents(ctx, deps);
  const waiting = agents.find((a) => a.awaiting);
  if (waiting) return waiting;
  const blocked = agents.find((a) => a.state === "blocked");
  return blocked ?? null;
}

/** A diagnostic line for the "no awaiting agent" failure. */
function describeAgents(agents: LiveAgent[]): string {
  if (agents.length === 0) return "no agents were reported by the server";
  return agents
    .map((a) => `${a.label}=${a.state}${a.awaiting ? "/prompt" : ""}`)
    .join(", ");
}

/* ------------------------------------------------------------------ */
/* tasks                                                               */
/* ------------------------------------------------------------------ */

export interface TaskDeps {
  fixture: WorkflowFixture;
}

/**
 * Edit and save a file with a real TUI editor through the client.
 * This is the terminal-compatibility core: a full-screen application
 * (Neovim) has to render, receive Escape, and receive `:wq`.
 */
export function editorRoundTripTask(deps: TaskDeps): WorkflowTask {
  const text = "hello-from-client";
  return {
    id: "terminal.editor.roundtrip",
    dimension: "terminal-compatibility",
    title: "Edit and save a file with Neovim through the client",
    deadlineMs: 45_000,
    async act(side, ctx) {
      const paneId = deps.fixture.panes["wf-edit"];
      if (!paneId) throw new Error("editor pane missing");
      // Client-agnostic (issue #640): reaching the pane, typing into it and
      // sending the editor chords are the client's business; what the
      // corpus judges is the *result* — the file on disk.
      const client = ctx.client;
      if (!client) throw new Error("no client driver");
      await client.selectWorkspace(
        deps.fixture.labels["wf-edit"] ?? "wf-edit",
        deps.fixture.workspaces["wf-edit"] ?? "",
      );
      await client.focusPane(paneId, deps.fixture.labels["wf-edit"] ?? "wf-edit");
      // Readiness is proven through the server's own pane read: a
      // full-screen editor renders into a canvas, so the screen is not
      // readable from the client (the attach stream is the truth,
      // AGENTS.md §3).
      const readyBy = Date.now() + 15_000;
      for (;;) {
        const tail = ctx.herdr(["pane", "read", paneId, "--source", "recent", "--lines", "10"]);
        if (tail.includes("target.txt")) break;
        if (Date.now() > readyBy) throw new Error("nvim never became ready in the pane");
        await sleep(300);
      }
      await client.pressKey("i");
      await sleep(150);
      await client.sendText(text);
      await sleep(150);
      await client.pressKey("Escape");
      await sleep(150);
      await client.sendText(":wq");
      await sleep(150);
      await client.pressKey("Enter");
      await sleep(2500);
    },
    async verify(side, ctx) {
      const content = ctx.readFile(deps.fixture.editFile);
      const wrote = content.includes(text);
      const client = ctx.client;
      if (!client) throw new Error("no client driver");
      const screen = (await client.visibleText()).slice(0, 400);
      return {
        pass: wrote,
        failure: wrote ? undefined : "the edited text never reached the file on disk",
        detail: { fileContent: content, screen },
      };
    },
  };
}

/**
 * Read back through the scrollback. The TUI shows the text; the GUI
 * renders the terminal into a canvas, so the GUI is judged by the
 * scroll offset it reports plus the scrollback the server holds.
 */
export function scrollbackReadTask(deps: TaskDeps): WorkflowTask {
  return {
    id: "terminal.scrollback.read",
    dimension: "information-visibility",
    title: "Scroll back through a long output and read earlier rows",
    deadlineMs: 30_000,
    async act(side, ctx) {
      const paneId = deps.fixture.panes["wf-scroll"];
      if (!paneId) throw new Error("scroll pane missing");
      if (side === "tui") {
        await ctx.client!.selectWorkspace(
          deps.fixture.labels["wf-scroll"] ?? "wf-scroll",
          deps.fixture.workspaces["wf-scroll"] ?? "",
        );
        await focusPaneTui(ctx.tui!, ctx.herdrJson, paneId);
        await sleep(400);
        // Enough wheel ticks to move well past 100 rows of scrollback —
        // the verify threshold is "the viewport left the bottom".
        await wheelUpTui(ctx.tui!, 3, 60);
      } else if (side === "gui") {
        await openWorkspaceGui(ctx.gui!, deps.fixture.labels["wf-scroll"] ?? "wf-scroll", paneId);
        await focusPaneGui(ctx.gui!, terminalSelector(paneId));
        await wheelUpGui(ctx.gui!, terminalSelector(paneId), 10, 12);
        await sleep(600);
      } else {
        // native: the client-agnostic surface — the host turns the
        // scroll verb into real wheel events on the mounted surface.
        const client = ctx.client;
        if (!client?.scrollUp) throw new Error("the native client has no scroll affordance");
        await client.selectWorkspace(
          deps.fixture.labels["wf-scroll"] ?? "wf-scroll",
          deps.fixture.workspaces["wf-scroll"] ?? "",
        );
        await client.focusPane(paneId, deps.fixture.labels["wf-scroll"] ?? "wf-scroll");
        // Well past the 100-row verify threshold: scroll is
        // host-mediated (`pane.scroll` round-trips), so request
        // generous headroom and give the last `scroll_changed` report
        // time to land before verify reads the screen.
        await client.scrollUp!(paneId, 600);
        await sleep(2000);
      }
    },
    async verify(side, ctx) {
      if (side === "tui" || side === "native") {
        // Both text-rendering clients are judged on what is on screen:
        // the TUI's pty grid, the native host's rendered terminal rows.
        // The native scroll is host-mediated — the last
        // `pane.scroll_changed` can land after `act` returns, so the
        // screen is re-read until the deadline instead of judged once.
        let screen = "";
        if (side === "tui") {
          screen = ctx.tui!.screenText();
        } else {
          const readBy = Date.now() + 10_000;
          for (;;) {
            screen = await ctx.client!.visibleText();
            const seen = [...screen.matchAll(/SCROLL-(\d+)/g)].map((m) => Number(m[1]));
            if (seen.length > 0 && Math.min(...seen) < 700) break;
            if (screen.includes("TOP-MARKER")) break;
            if (Date.now() > readBy) break;
            await sleep(500);
          }
        }
        const rows = [...screen.matchAll(/SCROLL-(\d+)/g)].map((m) => Number(m[1]));
        if (rows.length === 0) {
          return {
            pass: false,
            failure: `no scrollback rows visible in the ${side === "tui" ? "TUI" : "native client"}`,
            detail: { screen },
          };
        }
        const min = Math.min(...rows);
        const topMarker = screen.includes("TOP-MARKER");
        // The bottom of the buffer is row 800; a viewport that still
        // starts at 799+ did not scroll back at all.
        const scrolled = min < 700 || topMarker;
        return {
          pass: scrolled,
          failure: scrolled ? undefined : `the viewport never moved back (lowest visible row ${min})`,
          detail: { minVisibleRow: min, topMarker, rows: rows.length },
        };
      }
      // The scroll_changed -> bridge snapshot -> observe chain is
      // asynchronous: on a loaded host the offset can land after act()
      // returns, so the GUI is polled to a bounded deadline like the
      // native side instead of being judged on a single read (the
      // first Windows run failed here with the server already showing
      // offset_from_bottom=144 — the scroll worked, the read was early).
      let offsets: number[] = [];
      const observeBy = Date.now() + 10_000;
      for (;;) {
        const state = await ctx.gui!.evaluate<{ terminals: Record<string, number> }>(
          "window.__herdrT3Ui.observe()",
        );
        offsets = Object.values(state.terminals ?? {});
        if (offsets.some((offset) => offset > 0) || Date.now() > observeBy) break;
        await sleep(500);
      }
      const scrolled = offsets.some((offset) => offset > 0);
      const server = ctx.herdr([
        "pane",
        "read",
        deps.fixture.panes["wf-scroll"] ?? "",
        "--lines",
        "5",
      ]);
      return {
        pass: scrolled && server.includes("SCROLL-"),
        failure: scrolled
          ? server.includes("SCROLL-")
            ? undefined
            : "the pane has no scrollback to read"
          : "the terminal never reported a scroll offset",
        detail: { offsets, serverHead: server.slice(0, 200) },
      };
    },
  };
}

/**
 * Several agents at once: the user must see who is working, who is
 * blocked and who is idle without opening another tool.
 */
export function agentVisibilityTask(deps: TaskDeps): WorkflowTask {
  return {
    id: "agents.visibility",
    dimension: "agent-management",
    title: "See every agent and its state at a glance",
    deadlineMs: 30_000,
    async act(side, ctx) {
      // Client-agnostic (issue #640): the client knows whether it needs a
      // goto picker (TUI) or a click (GUI, and later the native client).
      const client = ctx.client;
      if (!client) throw new Error("no client driver");
      await client.selectWorkspace(
        deps.fixture.labels["wf-agents"] ?? "wf-agents",
        deps.fixture.workspaces["wf-agents"] ?? "",
      );
      // The Agents region is a set of collapsible shelves (issue #211):
      // Attention defaults expanded, every other section collapsed —
      // an idle agent's name is behind a shelf a user opens with one
      // click. Expand every collapsed shelf the way a user would before
      // judging visibility.
      await client.expandAgentShelves();
    },
    async verify(side, ctx) {
      const labels = deps.fixture.agents.map((a) => a.label);
      // The agent list is filled from the snapshot, so the client needs
      // a moment to render it. Waiting for the labels is the check
      // itself — a client that never shows them fails on the deadline.
      const client = ctx.client;
      if (!client) throw new Error("no client driver");
      let text = "";
      const visibleBy = Date.now() + 12_000;
      for (;;) {
        text = await client.visibleText();
        if (labels.every((label) => text.includes(label))) break;
        if (Date.now() > visibleBy) break;
        await sleep(400);
      }
      const missing = labels.filter((label) => !text.includes(label));
      const states = ["working", "blocked", "idle"].filter((state) =>
        text.toLowerCase().includes(state),
      );
      // The server must agree with what the client shows, otherwise the
      // client is displaying stale or invented state.
      const listed = ctx.herdr(["agent", "list"]);
      const serverHasAll = labels.every((label) => listed.includes(label));
      return {
        pass: missing.length === 0 && serverHasAll,
        failure:
          missing.length > 0
            ? `agents not visible in the client: ${missing.join(", ")}`
            : serverHasAll
              ? undefined
              : "the server does not list the reported agents",
        detail: {
          missing,
          visibleStates: states,
          screenSample: text.slice(0, 1200),
          serverSample: listed.slice(0, 800),
        },
      };
    },
  };
}

/**
 * Answer a blocked agent. The agent is a real CLI waiting for an answer
 * in its own terminal, so the user action is the same on both sides:
 * focus the agent's pane and answer the question that is on screen.
 *
 * The dedicated message dialog is a *different* path and is covered by
 * the exploratory review, not here — this task asks the question a day
 * of work actually asks: can I answer the agent from the client I am
 * looking at?
 */
export function agentPromptTask(deps: TaskDeps): WorkflowTask {
  // The pane `act` answered — `verify` must judge THAT pane, not
  // whatever agent happens to be awaiting later.
  let answeredPaneId = "";
  return {
    id: "agents.blocked.prompt",
    dimension: "agent-management",
    title: "Answer an agent that is blocked and waiting",
    deadlineMs: 60_000,
    async act(side, ctx) {
      // Awaiting is a live property, not a seed-time one: an agent can
      // reach its question after the fixture's polling window closed.
      // Wait bounded for one to appear before declaring the
      // precondition unmet.
      let target: LiveAgent | null = null;
      const targetBy = Date.now() + 20_000;
      for (;;) {
        target = awaitingAgent(ctx, deps);
        if (target || Date.now() > targetBy) break;
        await sleep(700);
      }
      if (!target) {
        throw new Error(
          `no agent is waiting for an answer (${describeAgents(liveAgents(ctx, deps))})`,
        );
      }
      const paneId = target.paneId;
      answeredPaneId = paneId;
      if (side === "tui") {
        // The picker's search covers agents, so the agent is reached the
        // way a user reaches it: search its name, not a pane id.
        await gotoTuiQuery(
          ctx.tui!,
          ctx.herdrJson,
          target?.label ?? "",
          (focusedPaneId: string) => focusedPaneId === paneId,
        );
        await focusPaneTui(ctx.tui!, ctx.herdrJson, paneId);
      } else if (side === "gui") {
        await openWorkspaceGui(ctx.gui!, deps.fixture.labels["wf-agents"] ?? "wf-agents", paneId);
        await focusPaneGui(ctx.gui!, terminalSelector(paneId));
      } else {
        // native: same user action through the client-agnostic surface —
        // focus the agent's pane.
        const client = ctx.client;
        if (!client) throw new Error("no client driver");
        await client.selectWorkspace(
          deps.fixture.labels["wf-agents"] ?? "wf-agents",
          deps.fixture.workspaces["wf-agents"] ?? "",
        );
        await client.focusPane(paneId, deps.fixture.labels["wf-agents"] ?? "wf-agents");
      }
      // Let the focus land before the first key: on the native leg the
      // window-focus half of `focusPane` is applied on the next render,
      // and the first keystroke after a pane switch is occasionally
      // swallowed whole (same failure mode the TUI chord retry covers).
      await sleep(600);
      // Move from the default choice to the accepting one, then pick
      // it — and keep answering while the agent stacks another gate
      // (a trust check followed by a hooks review is two prompts, and
      // a user simply answers the next one). Bounded: an agent that
      // still asks after this many answers is reported by verify.
      // `client.pressKey` emits the same bytes/events the per-side
      // drivers used before (ArrowDown + Enter), so the loop is
      // client-agnostic.
      const client = ctx.client;
      if (!client) throw new Error("no client driver");
      // Answer the way a careful user does: read the highlighted option
      // before confirming. The first ArrowDown after a pane switch is
      // occasionally swallowed whole, and a blind Enter then picks the
      // default — for the trust gate that default is "No, exit", which
      // kills the agent while its prompt text stays on screen.
      for (let attempt = 0; attempt < 6; attempt++) {
        const selected = selectedOption(ctx, paneId);
        if (selected !== null && REJECT_OPTION.test(selected)) {
          await client.pressKey("ArrowDown");
          await sleep(500);
          continue;
        }
        await client.pressKey("Enter");
        await sleep(2500);
        if (!paneAwaitingAnswer(ctx, paneId)) break;
      }
      await sleep(500);
    },
    async verify(side, ctx) {
      const paneId = answeredPaneId || awaitingAgent(ctx, deps)?.paneId || "";
      // `pane read` returns scrollback too: a dismissed dialog's text
      // stays in history forever, so the whole window can never be the
      // signal. Only the tail — what is on screen NOW — tells whether
      // the agent is still asking.
      const output = ctx.herdr(["pane", "read", paneId, "--source", "recent", "--lines", "80"]);
      const tail = output.trimEnd().split("\n").slice(-15).join("\n");
      // `recent` carries scrollback: a dismissed dialog can still match
      // AWAITING_PROMPT. The visible screen is the authority on whether
      // the agent is asking NOW — record it so a failure shows which
      // one disagreed.
      let visibleTail = "";
      try {
        const visible = ctx.herdr([
          "pane",
          "read",
          paneId,
          "--source",
          "visible",
          "--lines",
          "80",
        ]);
        visibleTail = visible.trimEnd().split("\n").slice(-15).join("\n");
      } catch {
        // Fall back to the `recent` tail when the visible screen cannot
        // be read — the old signal beats none.
        visibleTail = tail;
      }
      // The visible screen is the authority: scrollback keeps a
      // dismissed dialog's text forever, so `recent` alone reports
      // "still asking" for an agent that already answered.
      const stillAsking = AWAITING_PROMPT.test(visibleTail);
      const state = ctx.herdr(["agent", "list"]);
      const blocked = state.includes('"agent_status":"blocked"');
      const answered = !stillAsking;
      return {
        pass: answered,
        failure: answered
          ? undefined
          : side === "tui"
            ? "the answer never reached the blocked agent"
            : "the answer never reached the blocked agent through the GUI",
        detail: {
          answered,
          stillBlocked: blocked,
          paneTail: output.slice(-700),
          visibleTail: visibleTail.slice(-500),
          agentList: state.slice(0, 600),
        },
      };
    },
  };
}

/**
 * Work continuity across workspace moves: the editor pane, the running
 * process and the agent states must survive a detour to another
 * workspace and back.
 */
export function workspaceContinuityTask(deps: TaskDeps): WorkflowTask {
  return {
    id: "workspace.switch.continuity",
    dimension: "response-performance",
    title: "Move between workspaces without losing work or agent state",
    deadlineMs: 40_000,
    async act(side, ctx) {
      const client = ctx.client;
      if (!client) throw new Error("no client driver");
      for (const key of ["wf-scroll", "wf-agents", "wf-edit"]) {
        await client.selectWorkspace(
          deps.fixture.labels[key] ?? key,
          deps.fixture.workspaces[key] ?? "",
        );
      }
    },
    async verify(side, ctx) {
      const snapshot = ctx.herdr(["api", "snapshot"]);
      const labels = deps.fixture.agents.map((a) => a.label);
      const missingAgents = labels.filter((label) => !snapshot.includes(label));
      const statesKept = ["working", "blocked", "idle"].filter((s) => snapshot.includes(s));
      const editorAlive = ctx.herdr([
        "pane",
        "process-info",
        "--pane",
        deps.fixture.panes["wf-edit"] ?? "",
      ]).length > 0;
      const client = ctx.client;
      if (!client) throw new Error("no client driver");
      const text = await client.visibleText();
      const editorVisible = text.includes("target.txt") || text.includes("wf-edit");
      return {
        pass: missingAgents.length === 0 && editorAlive && editorVisible,
        failure:
          missingAgents.length > 0
            ? `agent state lost after switching workspaces: ${missingAgents.join(", ")}`
            : !editorAlive
              ? "the editor process did not survive the workspace detour"
              : !editorVisible
                ? "the client did not show the editor workspace after coming back"
                : undefined,
        detail: {
          missingAgents,
          statesKept,
          editorAlive,
          editorVisible,
          screenSample: text.slice(0, 600),
        },
      };
    },
  };
}

/**
 * Client restart: the user's session, agents and processes belong to
 * the server, so a client restart must not cost any of them.
 */
export function clientRestartTask(deps: TaskDeps): WorkflowTask {
  return {
    id: "client.restart.continuity",
    dimension: "reconnect",
    title: "Restart the client without losing sessions, agents or processes",
    deadlineMs: 60_000,
    async act(side, ctx) {
      if (side === "tui") {
        await ctx.tui!.quit();
        const restarted = await TuiDriver.start({ session: ctx.session, rows: 30, cols: 100 });
        ctx.tui = restarted;
        await sleep(2500);
      } else if (side === "native") {
        // The host process is the client: kill it and respawn — the
        // herdr session, agents and panes all live server-side.
        if (!ctx.native) throw new Error("no native host driver");
        await ctx.native.restart();
        // The respawned host re-attaches to the bridge; give the first
        // snapshot + terminal mounts a moment before verifying.
        const client = ctx.client;
        if (!client) throw new Error("no client driver");
        const deadline = Date.now() + 20_000;
        for (;;) {
          const text = await client.visibleText().catch(() => "");
          if (text.trim().length > 0) break;
          if (Date.now() > deadline) throw new Error("the native client never came back after restart");
          await sleep(500);
        }
      } else {
        await ctx.gui!.send("Page.reload", { ignoreCache: false });
        // The renderer needs a moment before __herdrT3Ui exists again —
        // poll instead of assuming it is already back.
        const deadline = Date.now() + 20_000;
        for (;;) {
          const ok = await ctx.gui!
            .evaluate<boolean>("!!window.__herdrT3Ui?.observe")
            .catch(() => false);
          if (ok) break;
          if (Date.now() > deadline) throw new Error("the app never came back after reload");
          await sleep(500);
        }
        await ctx.gui!.evaluate("window.__herdrT3Ui.observe()");
      }
    },
    async verify(side, ctx) {
      const snapshot = ctx.herdr(["api", "snapshot"]);
      const labels = deps.fixture.agents.map((a) => a.label);
      const missing = labels.filter((label) => !snapshot.includes(label));
      // The rendered-text clients are judged on what is on screen after
      // the restart; the TUI on its pty grid.
      const text =
        side === "tui" ? ctx.tui!.screenText() : await ctx.client!.visibleText();
      const clientAlive = text.trim().length > 0;
      return {
        pass: missing.length === 0 && clientAlive,
        failure:
          missing.length > 0
            ? `agents did not survive the client restart: ${missing.join(", ")}`
            : !clientAlive
              ? "the client came back blank"
              : undefined,
        detail: { missing, screenSample: text.slice(0, 600) },
      };
    },
  };
}

/** Every task of the corpus, in execution order. */
export function workflowTasks(deps: TaskDeps): WorkflowTask[] {
  return [
    editorRoundTripTask(deps),
    scrollbackReadTask(deps),
    agentVisibilityTask(deps),
    agentPromptTask(deps),
    workspaceContinuityTask(deps),
    clientRestartTask(deps),
  ];
}
