import { useState } from "react";
import type { Meta, StoryObj } from "@storybook/react-vite";

import type { AgentStatus } from "../../../../shared/protocol.ts";
import { Button } from "../ui/actions/button.tsx";
import { AgentIdentityIcon } from "../agent/identityIcon.tsx";

const meta = {
  title: "Agents/IdentityIcon",
  component: AgentIdentityIcon,
} satisfies Meta<typeof AgentIdentityIcon>;

export default meta;
type Story = StoryObj<typeof meta>;

const STATUSES: AgentStatus[] = [
  "working",
  "blocked",
  "done",
  "idle",
  "unknown",
  "sleeping",
];
const AGENTS = ["claude", "codex", "gemini", "devin", "amp", null] as const;

export const Statuses: Story = {
  args: { agent: "claude", status: "working" },
  render: () => (
    <div className="flex flex-col gap-4">
      {STATUSES.map((status) => (
        <div key={status} className="flex items-center gap-3">
          <span className="w-20 text-xs text-muted-foreground">{status}</span>
          <div className="flex items-center gap-2">
            {AGENTS.map((agent) => (
              <div key={String(agent)} className="flex flex-col items-center gap-1">
                <AgentIdentityIcon agent={agent} status={status} />
                <span className="text-4xs text-muted-foreground">
                  {agent ?? "generic"}
                </span>
              </div>
            ))}
          </div>
        </div>
      ))}
    </div>
  ),
};

export const ZoomedMarkers: Story = {
  args: { agent: "claude", status: "working" },
  render: () => (
    <div className="flex items-start gap-10">
      {STATUSES.map((status) => (
        <div key={status} className="flex flex-col items-center gap-2">
          <div className="origin-top-left scale-[4]">
            <AgentIdentityIcon agent="claude" status={status} />
          </div>
          <span className="text-xs text-muted-foreground">{status}</span>
        </div>
      ))}
    </div>
  ),
};

/** Cycle through every status to watch the marker pop/exit transitions. */
export const StatusTransitions: Story = {
  args: { agent: "claude", status: "working" },
  render: function Render() {
    const [index, setIndex] = useState(0);
    const status = STATUSES[index % STATUSES.length]!;
    return (
      <div className="flex flex-col items-start gap-4">
        <div className="flex items-center gap-3">
          <AgentIdentityIcon agent="claude" status={status} />
          <span className="text-sm text-muted-foreground">{status}</span>
        </div>
        <div className="flex gap-2">
          <Button
            size="xs"
            variant="secondary"
            onClick={() => setIndex((i) => (i + STATUSES.length - 1) % STATUSES.length)}
          >
            ← prev
          </Button>
          <Button size="xs" variant="secondary" onClick={() => setIndex((i) => i + 1)}>
            next →
          </Button>
        </div>
      </div>
    );
  },
};

/** `md` (20px, agent rows) vs `sm` (16px, dense chrome) — same grammar. */
export const Sizes: Story = {
  args: { agent: "claude", status: "working" },
  render: () => (
    <div className="flex flex-col gap-6">
      {(["md", "sm"] as const).map((size) => (
        <div key={size} className="flex flex-col gap-2">
          <span className="text-xs text-muted-foreground">
            size=&quot;{size}&quot;
          </span>
          <div className="flex items-center gap-4">
            {STATUSES.map((status) => (
              <AgentIdentityIcon
                key={status}
                agent="claude"
                status={status}
                size={size}
              />
            ))}
          </div>
        </div>
      ))}
    </div>
  ),
};

/** Hover each glyph: the icon lifts, the ring stroke swells, quiet rings brighten. */
export const HoverFeedback: Story = {
  args: { agent: "claude", status: "working" },
  render: () => (
    <div className="flex flex-col gap-4">
      <p className="text-xs text-muted-foreground">
        Hover each glyph — the icon scales up, the ring stroke thickens and
        dimmed rings regain opacity.
      </p>
      <div className="flex items-center gap-6">
        {STATUSES.map((status) => (
          <div key={status} className="flex flex-col items-center gap-2">
            <AgentIdentityIcon agent="claude" status={status} />
            <span className="text-xs text-muted-foreground">{status}</span>
          </div>
        ))}
      </div>
    </div>
  ),
};

/** Mock of the sidebar agent rows the ring leads — status name kept out of the row, as in the app. */
export const SidebarAgentRows: Story = {
  args: { agent: "claude", status: "working" },
  render: () => {
    const rows: { agent: string | null; status: AgentStatus; label: string }[] = [
      { agent: "claude", status: "working", label: "refactor auth flow" },
      { agent: "codex", status: "working", label: "fix flaky test" },
      { agent: "gemini", status: "blocked", label: "awaiting input" },
      { agent: "devin", status: "done", label: "bump deps" },
      { agent: "amp", status: "idle", label: "idle session" },
      { agent: null, status: "unknown", label: "unknown harness" },
    ];
    return (
      <div className="flex w-64 flex-col gap-0.5 rounded-lg border border-sidebar-border bg-sidebar p-2">
        {rows.map((row) => (
          <div
            key={row.label}
            className="group/agent flex items-center gap-2 rounded-md px-2 py-1.5 text-sm text-sidebar-foreground"
          >
            <AgentIdentityIcon agent={row.agent} status={row.status} />
            <span className="min-w-0 flex-1 truncate">{row.label}</span>
          </div>
        ))}
      </div>
    );
  },
};
