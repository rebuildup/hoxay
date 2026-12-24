/*
 * App root for the T3 Code shell (issue #83, ADR-0008) with the Herdr
 * bridge behind it (issue #84): AppShell (sidebar chrome) + routed
 * content (workspace view or settings modal) + command palette. The
 * bridge store owns connection/snapshot state; components derive views.
 */
import { useEffect, useState } from "react";

import { TooltipProvider } from "./components/ui/overlays/tooltip.tsx";
import { SidebarInset } from "./components/ui/layout/sidebar.tsx";
import {
  initAppearance,
  onAppearanceChange,
  type AppearanceMode,
} from "./lib/prefs/theme.ts";
import { getAppearanceMode } from "./lib/prefs/theme.ts";
import { syncDocumentElectronPlatformClasses, syncDocumentWindowControlsOverlayClass } from "./lib/desktop/controlsOverlay.ts";
import { AppShell } from "./AppShell.tsx";
import { WorkspaceHeader } from "./shell/chrome/WorkspaceHeader.tsx";
import { WorkspaceCanvas } from "./shell/canvas/workspace.tsx";
import { RightPanel } from "./shell/panels/RightPanel.tsx";
import { SettingsModal } from "./shell/overlays/SettingsModal.tsx";
import { CommandMenu } from "./shell/overlays/CommandMenu.tsx";
import { HelpOverlay } from "./shell/overlays/HelpOverlay.tsx";
import { matchKeybind } from "./lib/keybinds.ts";
import { isAppChordAction, runAppChord } from "./shell/chords.ts";
import { isEditableTarget } from "./lib/prefs/shortcuts.ts";
import { NoticeToasts } from "./shell/overlays/NoticeToasts.tsx";
import { observeSnapshotAttention } from "./shell/notifications/attention.ts";
import { initRouter, useRoute } from "./shell/nav/router.ts";
import { callRpc, ensureMachine, getBridgeState, initBridge, selectWorkspace } from "./shell/bridge/connection.ts";
import { useMachineSelection } from "./shell/bridge/view.ts";
import { initInbox } from "./shell/plugins/agent/inbox.ts";
import { initAutomations } from "./shell/plugins/activity/automations.ts";
import { initConversations } from "./shell/plugins/agent/conversations.ts";
import { initUsage } from "./shell/plugins/platform/usage.ts";
import { initArtifacts } from "./shell/plugins/activity/artifacts.ts";
import { initHandoffs } from "./shell/plugins/agent/handoffs.ts";
import { initLastPaneTracking } from "./lib/pane/previousFocus.ts";
import { initSessions } from "./shell/plugins/agent/sessions.ts";
import { initControls } from "./shell/plugins/agent/controls.ts";
import { initTextgen } from "./shell/plugins/platform/textgen.ts";
import { initSecrets } from "./shell/plugins/platform/secrets.ts";
import { initMachines } from "./shell/plugins/platform/machines.ts";
import { initMcp } from "./shell/plugins/platform/mcp.ts";

import { onSnapshot } from "./lib/client/api.ts";
import type { SessionSnapshot } from "../../shared/protocol.ts";
import { isElectron } from "./lib/client/env.ts";

export default function App() {
  const route = useRoute();
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [helpOpen, setHelpOpen] = useState(false);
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
    initLastPaneTracking();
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
      // App chords resolve through the canonical registry
      // (shared/keybinds.json via src/lib/keybinds.ts, #1287) — the
      // same source the help overlay renders.
      const matched = matchKeybind(event, "global");
      if (!matched) return;
      const id = matched.action.id;
      if (id === "app.palette") {
        event.preventDefault();
        setPaletteOpen((open) => !open);
      } else if (id === "app.help") {
        // ⌘/ / Ctrl+/ — herdr's `help` keybind equivalent (issue #1287).
        event.preventDefault();
        setHelpOpen((open) => !open);
      } else if (paletteOpen || helpOpen) {
        // Overlay-owned chords stay swallowed: ⌘W must never reach the
        // window-close accelerator while a dialog is up (issue #1278).
        event.preventDefault();
      } else if (isAppChordAction(id)) {
        // Tab/pane chords (issue #1278) — tab.*/pane.* RPCs against the
        // routed workspace. The chord is always consumed, even with no
        // reachable target, so ⌘W/⌘⌥W can never fall through to the
        // window-close accelerator. Dispatch is skipped while key
        // repeat, IME composition, an editable target (the
        // `.ghostty-input` terminal exemption included) or an open
        // dialog/menu/palette owns the key — the same guard contract
        // the canvas pane chords apply (workspace.tsx).
        event.preventDefault();
        if (event.repeat || event.isComposing) return;
        const target = event.target;
        if (target instanceof HTMLElement) {
          if (target.closest(".ghostty-input") === null && isEditableTarget(target)) return;
          if (target.closest('[role="dialog"], [role="menu"], [data-command-palette]')) return;
        }
        runAppChord(id, matched.arg);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [paletteOpen, helpOpen]);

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
        <CommandMenu
          open={paletteOpen}
          onOpenChange={setPaletteOpen}
          onOpenHelp={() => {
            setPaletteOpen(false);
            setHelpOpen(true);
          }}
        />
        <HelpOverlay open={helpOpen} onOpenChange={setHelpOpen} />
        <NoticeToasts />
      </AppShell>
    </TooltipProvider>
  );
}
