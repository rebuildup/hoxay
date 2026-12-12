/**
 * Mock of the native product host's JSON-lines surface (issue #640).
 *
 * It speaks the same protocol as `../../../crates/herdr-ui`'s observation surface
 * (`./drivers/native.ts`): requests on stdin, one JSON reply
 * per line on stdout. The state is a tiny in-memory shell so the client
 * can be exercised without the real app.
 *
 * Used by `native.test.ts` — the real host implements the same contract.
 */
import { join } from "node:path";

interface Request {
  id: number;
  cmd: "act" | "observe" | "setup" | "shutdown";
  action?: string;
  target?: string;
  params?: Record<string, unknown>;
  assert?: string;
}

const workspaces = [
  { machine: "local", workspace_id: "w1", title: "wf-edit", selected: true },
  { machine: "local", workspace_id: "w2", title: "wf-agents", selected: false },
];

const agents = [
  { id: "p1", label: "alpha", state: "blocked" },
  { id: "p2", label: "beta", state: "working" },
];

const log: string[] = [];

function reply(id: number, ok: boolean, value?: unknown, error?: string): string {
  return JSON.stringify(ok ? { id, ok: true, value } : { id, ok: false, error });
}

const decoder = new TextDecoder();
let buf = "";

// Bun's stdin is a Node-style readable stream (not a web ReadableStream),
// so the lines are collected from its "data" events.
process.stdin.on("data", (chunk: Buffer) => {
  buf += decoder.decode(chunk, { stream: true });
  let nl: number;
  while ((nl = buf.indexOf("\n")) >= 0) {
    const line = buf.slice(0, nl).trim();
    buf = buf.slice(nl + 1);
    if (!line) continue;
    const req = JSON.parse(line) as Request;
    switch (req.cmd) {
      case "observe": {
        if (req.assert === "state.workspaces") {
          console.log(reply(req.id, true, workspaces));
        } else if (req.assert === "state.visible_text") {
          const selected = workspaces.find((w) => w.selected)?.title ?? "";
          console.log(reply(req.id, true, `hoxay\n${selected}\n${agents.map((a) => a.label).join("\n")}`));
        } else if (req.assert === "state.agents") {
          console.log(reply(req.id, true, agents));
        } else {
          console.log(reply(req.id, false, undefined, `unknown assert ${req.assert}`));
        }
        break;
      }
      case "act": {
        log.push(`${req.action} ${req.target ?? ""} ${JSON.stringify(req.params ?? {})}`);
        if (req.action === "select" && req.target === "workspace.item") {
          const id = String(req.params?.["id"] ?? "");
          for (const w of workspaces) w.selected = w.workspace_id === id;
          console.log(reply(req.id, true, true));
        } else if (req.action === "select" && req.target === "terminal.pane") {
          console.log(reply(req.id, true, true));
        } else if (req.action === "input.text" || req.action === "input.key") {
          console.log(reply(req.id, true, true));
        } else if (req.action === "expand") {
          // The native shell has no collapsible agent shelves: the verb is
          // not implemented and answers "not available".
          console.log(reply(req.id, false, undefined, "no such affordance"));
        } else {
          console.log(reply(req.id, false, undefined, `unknown action ${req.action}`));
        }
        break;
      }
      case "shutdown": {
        console.log(reply(req.id, true, true));
        break;
      }
      default: {
        console.log(reply(req.id, false, undefined, `unknown cmd ${req.cmd}`));
      }
    }
  }
});

void join;
