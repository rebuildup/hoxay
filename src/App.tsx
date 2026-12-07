/*
 * App root for the T3 Code shell (issue #83, ADR-0008) with the Herdr
 * bridge behind it (issue #84): AppShell (sidebar chrome) + routed
 * content (workspace view or settings modal) + command palette. The
 * bridge store owns connection/snapshot state; components derive views.
 */
import { useEffect, useState } from "react";

import { TooltipProvider } from "./components/ui/part04/tooltip";
import { SidebarInset } from "./components/ui/part03/sidebar";
import {
  initAppearance,
  onAppearanceChange,
  type AppearanceMode,
} from "./lib/part04/theme";
import { getAppearanceMode } from "./lib/part04/theme";
import { syncDocumentElectronPlatformClasses, syncDocumentWindowControlsOverlayClass } from "./lib/part05/windowControlsOverlay";
import { AppShell } from "./shell/part01/AppShell";
import { WorkspaceHeader } from "./shell/part02/WorkspaceHeader";
import { WorkspaceCanvas } from "./shell/part02/WorkspaceCanvas";
import { RightPanel } from "./shell/part01/RightPanel";
import { SettingsModal } from "./shell/part02/SettingsModal";
import { CommandMenu } from "./shell/part01/CommandMenu";
import { NoticeToasts } from "./shell/part01/NoticeToasts";
import { observeSnapshotAttention } from "./shell/part03/attention";
import { initRouter, useRoute } from "./shell/part07/router";
import { callRpc, ensureMachine, getBridgeState, initBridge, selectWorkspace } from "./shell/part03/bridge";
import { useMachineSelection } from "./shell/part08/view";
import { initInbox } from "./shell/part05/inbox";
import { initAutomations } from "./shell/part03/automations";
import { initConversations } from "./shell/part04/conversations";
import { initUsage } from "./shell/part08/usage";
import { initArtifacts } from "./shell/part03/artifacts";
import { initHandoffs } from "./shell/part05/handoffs";
import { initSessions } from "./shell/part07/sessions";
import { initControls } from "./shell/part04/controls";
import { initTextgen } from "./shell/part08/textgen";
import { initSecrets } from "./shell/part07/secrets";
import { initMachines } from "./shell/part05/machines";
import { initMcp } from "./shell/part06/mcp";

import { onSnapshot } from "./lib/part01/api";
import type { SessionSnapshot } from "../shared/protocol";
import { isElectron } from "./lib/part01/env";

export default function App() {
  const route = useRoute();
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [, setAppearance] = useState<AppearanceMode>(getAppearanceMode());
  // Demand-driven detail (issue #585): declare which machine may render
  // full session detail; every other connected machine stays in summary
  // mode (sidebar structure + agent status only).
  useMachineSelection();

  useEffect(() => {
    initRouter();
    const disconnectBridge = initBridge();
    initInbox();
    initAutomations();
    initConversations();
    initUsage();
    initArtifacts();
    initHandoffs();
    initSessions();
    initControls();
    initTextgen();
    initSecrets();
    initMachines();
    initMcp();

    // Attention toasts (issue #113): diff each machine's pushed snapshots
    // for agent blocked/done transitions. The first snapshot per machine
    // is a baseline and never notifies.
    const previous = new Map<string, SessionSnapshot>();
    const offAttention = onSnapshot((snapshot, machine, probe) => {
      // Probe pushes (issue #212) are list data, not a live session: they
      // neither notify nor advance the baseline. The first live snapshot
      // still establishes the baseline.
      if (probe) return;
      observeSnapshotAttention(machine, previous.get(machine) ?? null, snapshot, {
        focusAgent: (m, workspaceId, paneId) => {
          selectWorkspace(m, workspaceId);
          void ensureMachine(m).then(() =>
            callRpc(m, "pane.focus", { pane_id: paneId }).catch(() => {}),
          );
        },
        // Notice meta line (issue #428): the machine registry label,
        // resolved lazily at notify time — no extra RPC.
        machineLabel: (m) => getBridgeState().machines[m]?.label,
      });
      previous.set(machine, snapshot);
    });
    initAppearance();
    const offAppearance = onAppearanceChange(() =>
      setAppearance(getAppearanceMode()),
    );
    return () => {
      disconnectBridge();
      offAttention();
      offAppearance();
    };
  }, []);

  useEffect(() => {
    if (isElectron) {
      return syncDocumentElectronPlatformClasses(navigator.platform);
    }
  }, []);

  useEffect(() => syncDocumentWindowControlsOverlayClass(), []);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setPaletteOpen((open) => !open);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const isSettingsOpen = route.name === "settings";

  return (
    <TooltipProvider>
      <AppShell>
        <SidebarInset className="h-dvh min-h-0">
          {/* Issue #333: the right panel docks beside the whole content
              column (header + canvas), T3 ChatView layout — surfaces are
              tabs, never modal, so the terminal stays live. */}
          <div className="flex min-h-0 min-w-0 flex-1">
            <div className="flex min-h-0 min-w-0 flex-1 flex-col">
              <WorkspaceHeader />
              <WorkspaceCanvas />
            </div>
            <RightPanel />
          </div>
        </SidebarInset>
        {isSettingsOpen ? <SettingsModal /> : null}
        <CommandMenu open={paletteOpen} onOpenChange={setPaletteOpen} />
        <NoticeToasts />
      </AppShell>
    </TooltipProvider>
  );
}
