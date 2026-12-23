import { usePaneDiagnostics } from "../../../lib/pane/diagnostics.ts";
import { AgentStatusBadge, agentStatusLabel, isKnownAgentStatus } from "../../agent/statusBadge.tsx";
import { PaneDetailsField, PaneProcessRow } from "../../dialogs/PaneDetailsDialog.tsx";
import {
  SurfaceDetailsSection,
  SurfaceEmpty,
  SurfaceLoadingRows,
  SurfaceNote,
} from "../surfaceLayout.tsx";
import type { AgentInfo, PaneInfo } from "../../../../../shared/protocol.ts";

/**
 * Docked "Agent details" right-panel surface (issue #922): the
 * `PaneDetailsDialog` field set — internal ids, cwd, process info,
 * `agent.explain` state and recent agent output — as a persistent
 * tab scoped to a pane, alongside the dialog/context-menu path that
 * stays for cross-machine rows. `pane`/`agent` resolve live from the
 * snapshot each render; a closed pane degrades to an empty state.
 */
export function AgentDetailsSurface({
  machine,
  pane,
  agent,
}: {
  machine: string;
  pane: PaneInfo | null;
  agent: AgentInfo | null;
}) {
  const paneId = pane?.pane_id ?? null;
  const isAgent = Boolean(pane?.agent);
  const { processInfo, processError, explain, recentOutput, outputTruncated } =
    usePaneDiagnostics(paneId, machine, isAgent);

  if (pane === null) {
    return (
      <div className="flex h-full min-h-0 flex-col">
        <SurfaceEmpty
          title="Pane unavailable"
          description="The pane this surface tracks is closed or no longer in the snapshot."
          className="py-8"
        />
      </div>
    );
  }

  const explainEntries = explain
    ? Object.entries(explain).filter(
        ([, v]) =>
          v === null ||
          ["string", "number", "boolean"].includes(typeof v),
      )
    : [];

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex h-full min-h-0 flex-col gap-3 overflow-y-auto p-3">
        <div className="flex min-w-0 items-center gap-2">
          <AgentStatusBadge status={pane.agent_status} agent={pane.agent} />
          <span className="min-w-0 truncate text-sm font-medium text-foreground">
            {isKnownAgentStatus(pane.agent_status)
              ? `${agentStatusLabel(pane.agent_status)} pane`
              : "Pane"}{" "}
            details
          </span>
        </div>

        <SurfaceDetailsSection title="Details">
          <div className="flex flex-col gap-1">
            <PaneDetailsField label="machine" value={machine} />
            <PaneDetailsField label="workspace" value={pane.workspace_id} />
            <PaneDetailsField label="tab" value={pane.tab_id} />
            <PaneDetailsField label="pane" value={pane.pane_id} />
            <PaneDetailsField label="terminal" value={pane.terminal_id} />
            <PaneDetailsField
              label="title"
              value={pane.terminal_title_stripped ?? pane.terminal_title ?? pane.title}
            />
            <PaneDetailsField label="label" value={pane.label} />
            <PaneDetailsField label="agent" value={pane.agent} />
            <PaneDetailsField
              label="agent name"
              value={agent?.name ?? pane.agent_session?.value ?? null}
            />
            <PaneDetailsField label="cwd" value={pane.cwd} />
            <PaneDetailsField label="foreground cwd" value={pane.foreground_cwd} />
            <PaneDetailsField
              label="agent session"
              value={
                pane.agent_session
                  ? `${pane.agent_session.agent} ${pane.agent_session.value}`
                  : null
              }
            />
            <PaneDetailsField
              label="scroll"
              value={
                pane.scroll?.offset_from_bottom !== undefined
                  ? `${pane.scroll.offset_from_bottom} rows above bottom`
                  : null
              }
            />
            <PaneDetailsField
              label="state seq"
              value={agent?.state_change_seq ?? null}
            />
            <PaneDetailsField
              label="completion seq"
              value={agent?.completion_seq ?? null}
            />
            <PaneDetailsField label="revision" value={pane.revision} />
          </div>
        </SurfaceDetailsSection>

        <SurfaceDetailsSection title="Process">
          {processError !== null ? (
            <SurfaceNote>process info unavailable: {processError}</SurfaceNote>
          ) : processInfo === null ? (
            <SurfaceLoadingRows label="Loading process info" rows={2} />
          ) : (
            <div className="flex flex-col gap-1">
              <PaneDetailsField label="shell pid" value={processInfo.shell_pid ?? null} />
              <PaneDetailsField label="tty" value={processInfo.tty} />
              {processInfo.foreground_processes.map((p) => (
                <PaneProcessRow key={p.pid} process={p} />
              ))}
            </div>
          )}
        </SurfaceDetailsSection>

        {isAgent ? (
          <SurfaceDetailsSection title="Agent state">
            {explainEntries.length > 0 ? (
              <div className="flex flex-col gap-1">
                {explainEntries.map(([key, value]) => (
                  <PaneDetailsField key={key} label={key} value={String(value)} />
                ))}
              </div>
            ) : (
              <SurfaceNote>no explanation available</SurfaceNote>
            )}
            {recentOutput !== null ? (
              <pre className="mt-1 max-h-48 overflow-auto rounded-md border border-border bg-muted/40 p-2 text-2xs whitespace-pre-wrap">
                {recentOutput}
                {outputTruncated ? "\n… (truncated)" : ""}
              </pre>
            ) : null}
          </SurfaceDetailsSection>
        ) : null}
      </div>
    </div>
  );
}
