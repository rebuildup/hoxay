/*
 * Sidebar body — T3 Code's Sidebar list structure (issue #83) driven by
 * real bridge data (issue #84): search field + primary action, workspace
 * rows grouped under machine folders when more than one machine is
 * configured, flat list otherwise (app-shell.md §2). Mutations go through
 * whitelisted herdr RPC; snapshots pushed by the bridge update the UI.
 */
import {
  Fragment,
  useCallback,
  type CSSProperties,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import {
  ChevronDownIcon,
  MonitorIcon,
  PlusIcon,
  SearchIcon,
  SquarePenIcon,
  UnplugIcon,
  WifiIcon,
  WifiOffIcon,
  XIcon,
} from "lucide-react";

import { cn } from "~/lib/prefs/shared.ts";
import {
  Sidebar,
  SidebarContent,
  SidebarGroup,
  SidebarInput,
  SidebarMenuButton,
  SidebarProvider,
} from "~/components/ui/layout/sidebar.tsx";
import { Button } from "~/components/ui/actions/button.tsx";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/overlays/tooltip.tsx";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from "~/components/ui/overlays/context-menu.tsx";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "~/components/ui/overlays/dialog.tsx";
import { CollapsibleSectionHeader } from "~/components/ui/layout/collapsible_section_header.tsx";
import { ShowMoreButton } from "~/components/ui/actions/show_more_button.tsx";
import { AgentRow, type AgentOrganizeAction } from "./AgentRow.tsx";
import { WorkspaceRow } from "./WorkspaceRow.tsx";
import { getGeneralSettings } from "~/lib/prefs/settings.ts";
import { getLocalStorageBoolean, setLocalStorageBoolean } from "~/lib/client/localStorage.ts";
import { createSidebarListMotion } from "~/lib/animate/sidebarListMotion.ts";
import { machineConnect, machineDisconnect } from "~/lib/client/api.ts";
import type { MachineInfo, PaneInfo, SessionSnapshot, WorkspaceInfo } from "../../../../shared/protocol.ts";
import { PaneDetailsDialog } from "~/components/dialogs/PaneDetailsDialog.tsx";
import {
  AGENT_SECTIONS,
  AGENT_SECTION_LABELS,
  COLLAPSIBLE_AGENT_SECTIONS,
  UNCAPPED_AGENT_SECTIONS,
  agentOrganizeKey,
  agentRowSignature,
  agentShelfEntryKey,
  agentShelfInitialLimit,
  agentShelfPage,
  collectAgentEntries,
  partitionAgents,
  shelfRows,
  type AgentListEntry,
  type AgentOrganizeMap,
  type AgentSection,
} from "../agents/logic.ts";
import {
  inboxOrganize,
  useInboxOrganize,
  useInboxStates,
} from "../plugins/agent/inbox.ts";
import {
  workspaceDropDecision,
  workspaceTitle,
} from "~/lib/model/workspace.ts";
import { moveInsertIndex } from "~/lib/list/reorder.ts";
import { awaitingFirstSnapshots, machineStale, useRouteWorkspace } from "../bridge/view.ts";
import { openSurface } from "../panels/rightPanelStore.ts";
import {
  callRpc,
  machineListOf,
  newWorkspace,
  useBridgeState,
} from "../bridge/connection.ts";
import { RenameDialog, type RenameTarget } from "~/components/dialogs/RenameDialog.tsx";
import { SidebarChromeFooter, SidebarChromeHeader } from "./sidebarFrame.tsx";
import { useWorkspaceBranchIndex } from "../git/worktrees.ts";
import { LOCAL_MACHINE } from "~/lib/client/api.ts";

interface RenameState {
  target: RenameTarget;
  machine: string;
}

function SidebarHeaderIconButton({
  label,
  tooltip = label,
  className,
  children,
  ...rest
}: {
  label: string;
  tooltip?: ReactNode;
  className?: string;
  children?: ReactNode;
} & Omit<
  React.ComponentProps<typeof SidebarMenuButton>,
  "children" | "className" | "tooltip" | "isActive" | "aria-label"
>) {
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <SidebarMenuButton
            size="icon"
            type="button"
            aria-label={label}
            {...rest}
            className={cn("relative size-7 shrink-0", className)}
          />
        }
      >
        {children}
        <span
          aria-hidden
          className="pointer-events-none absolute left-1/2 top-1/2 size-[max(100%,3rem)] -translate-1/2 pointer-fine:hidden"
        />
      </TooltipTrigger>
      <TooltipPopup side="top">{tooltip}</TooltipPopup>
    </Tooltip>
  );
}


function MachineFolderHeader({
  machine,
  count,
  collapsed,
  onToggle,
  onNewWorkspace,
}: {
  machine: MachineInfo;
  count: number;
  collapsed: boolean;
  onToggle: () => void;
  onNewWorkspace: () => void;
}) {
  const offline = machine.status !== "online" && machine.status !== "connecting";
  return (
    <li className="group/project-folder relative mt-2 list-none first:mt-0">
      <ContextMenu>
        <ContextMenuTrigger className="contents">
          {/* oxlint-disable-next-line herdr-t3/no-raw-control -- folder header row is a composite disclosure control, same pattern as T3 SidebarProjectFolderHeader */}
          <button
            type="button"
            aria-expanded={!collapsed}
            onClick={onToggle}
            className="flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-(--control-radius) px-(--sidebar-row-content-inset) text-left outline-none hover:bg-sidebar-row-hover focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
          >
            {offline ? (
              <WifiOffIcon className="size-4 shrink-0 text-sidebar-muted-foreground" />
            ) : (
              <MonitorIcon className="size-4 shrink-0 text-sidebar-muted-foreground" />
            )}
            <span
              className={cn(
                "min-w-0 flex-1 truncate text-sm font-medium",
                offline ? "text-sidebar-muted-foreground" : "text-sidebar-foreground/90",
              )}
            >
              {machine.label}
            </span>
            {collapsed ? (
              <span className="shrink-0 text-xs tabular-nums text-sidebar-muted-foreground group-hover/project-folder:invisible pointer-coarse:invisible">
                {count}
              </span>
            ) : null}
            {/* An expanded group with zero workspaces has nothing to
                disclose — hide the chevron instead of implying content
                (issue #130). */}
            {collapsed || count > 0 ? (
              <ChevronDownIcon
                aria-hidden
                className={cn(
                  "size-3 shrink-0 text-sidebar-muted-foreground transition-transform",
                  collapsed && "-rotate-90",
                )}
              />
            ) : null}
          </button>
          <span className="absolute inset-y-0 right-6 flex items-center opacity-0 focus-within:opacity-100 group-hover/project-folder:opacity-100 pointer-coarse:opacity-100">
            <Tooltip>
              <TooltipTrigger
                render={
                  <Button
                    size="icon-xs"
                    variant="ghost-muted"
                    aria-label={`New workspace on ${machine.label}`}
                    onClick={onNewWorkspace}
                  />
                }
              >
                <PlusIcon aria-hidden />
              </TooltipTrigger>
              <TooltipPopup>New workspace on {machine.label}</TooltipPopup>
            </Tooltip>
          </span>
        </ContextMenuTrigger>
        <ContextMenuContent>
          {offline ? (
            <ContextMenuItem onSelect={() => machineConnect(machine.id)}>
              <WifiIcon /> Connect
            </ContextMenuItem>
          ) : (
            <ContextMenuItem onSelect={() => machineDisconnect(machine.id)}>
              <UnplugIcon /> Disconnect
            </ContextMenuItem>
          )}
          <ContextMenuItem onSelect={onNewWorkspace}>
            <SquarePenIcon /> New workspace here
          </ContextMenuItem>
        </ContextMenuContent>
      </ContextMenu>
    </li>
  );
}


export function WorkspaceSidebarBody({ settingsOpen: _settingsOpen }: { settingsOpen: boolean }) {
  const bridge = useBridgeState();
  const { machine: routeMachine, view } = useRouteWorkspace();
  const [query, setQuery] = useState("");
  const [collapsedMachines, setCollapsedMachines] = useState<Record<string, boolean>>({});
  const [rename, setRename] = useState<RenameState | null>(null);
  const [confirmClose, setConfirmClose] = useState<{ machine: string; workspace: WorkspaceInfo } | null>(null);
  const searching = query.trim().length > 0;
  const branchIndex = useWorkspaceBranchIndex();
  // Workspace drag-reorder (issue #111): HTML5 drag on each row, drop maps
  // to herdr `workspace.move {workspace_id, insert_index}` within the same
  // machine's ordered workspace list. Disabled while search-filtered.
  const [wsDrag, setWsDrag] = useState<{ machine: string; id: string } | null>(null);
  const [wsDrop, setWsDrop] = useState<{ key: string; side: "before" | "after" } | null>(null);

  const machines = machineListOf(bridge);

  // Workspace rows per machine, from each machine's own snapshot. A
  // stale machine keeps its held snapshot's rows — rendered dimmed as
  // last-known (non-live) data — so workspace existence, connectivity
  // and reachability stay visible while the machine is offline.
  // Disabled machines are configuration-off, not offline: no rows.
  const workspacesByMachine = useMemo(() => {
    const map = new Map<string, WorkspaceInfo[]>();
    for (const m of machines) {
      map.set(
        m.id,
        m.enabled === false ? [] : (bridge.snapshots[m.id]?.workspaces ?? []),
      );
    }
    return map;
  }, [machines, bridge.snapshots]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const all: { machine: MachineInfo; workspace: WorkspaceInfo }[] = [];
    for (const m of machines) {
      for (const ws of workspacesByMachine.get(m.id) ?? []) {
        const branch = branchIndex.get(`${m.id}\n${ws.workspace_id}`);
        if (
          !q ||
          workspaceTitle(ws, branch).toLowerCase().includes(q) ||
          ws.workspace_id.toLowerCase().includes(q)
        ) {
          all.push({ machine: m, workspace: ws });
        }
      }
    }
    return all;
  }, [machines, workspacesByMachine, query, branchIndex]);

  // Per-machine ordered id lists for drop-index math (flat mode only —
  // grouped mode uses each folder's own `workspaces` array).
  const flatIdsByMachine = useMemo(() => {
    const map = new Map<string, string[]>();
    for (const f of filtered) {
      const list = map.get(f.machine.id) ?? [];
      list.push(f.workspace.workspace_id);
      map.set(f.machine.id, list);
    }
    return map;
  }, [filtered]);

  // Stale machines keep their held snapshot's rows (dimmed, non-live);
  // they stay routable but carry no drag source.
  const staleMachines = useMemo(
    () => new Set(machines.filter(machineStale).map((m) => m.id)),
    [machines],
  );
  const wsDragEnabled = !searching;
  const wsDragProps = (
    machineId: string,
    wsId: string,
    orderedIds: string[],
    index: number,
    key: string,
  ) => ({
    draggable: wsDragEnabled && !staleMachines.has(machineId),
    onDragStart: (e: DragEvent) => {
      setWsDrag({ machine: machineId, id: wsId });
      e.dataTransfer.setData("text/plain", wsId);
      e.dataTransfer.effectAllowed = "move";
    },
    onDragOver: (e: DragEvent) => {
      if (!wsDrag || wsDrag.machine !== machineId || wsDrag.id === wsId) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "move";
      const rect = e.currentTarget.getBoundingClientRect();
      setWsDrop({
        key,
        side: e.clientY < rect.top + rect.height / 2 ? "before" : "after",
      });
    },
    onDrop: (e: DragEvent) => {
      e.preventDefault();
      const drag = wsDrag;
      const side = wsDrop?.key === key ? wsDrop.side : "before";
      setWsDrag(null);
      setWsDrop(null);
      if (!drag || drag.machine !== machineId || drag.id === wsId) return;
      const from = orderedIds.indexOf(drag.id);
      if (from < 0) return;
      // herdr `insert_index` is a pre-removal insertion point (the item
      // lands before the element currently at that index; `length`
      // appends). Adjacent drops are no-ops. Verified on herdr 0.9.5.
      const insertIndex = moveInsertIndex(from, index, side);
      if (insertIndex === null) return;
      // Worktree blocks (issue #1283): a workspace with
      // `worktree.repo_key` drags its whole block via
      // `workspace.move_block`; linked worktrees and drops inside the
      // block are no-ops — see `workspaceDropDecision`.
      const decision = workspaceDropDecision(
        orderedIds,
        workspacesByMachine.get(machineId) ?? [],
        drag.id,
        orderedIds[index],
        insertIndex,
      );
      if (decision.kind === "none") return;
      if (decision.kind === "move_block") {
        void callRpc(machineId, "workspace.move_block", {
          workspace_ids: decision.workspace_ids,
          ...(decision.before_workspace_id
            ? { before_workspace_id: decision.before_workspace_id }
            : {}),
        });
        return;
      }
      void callRpc(machineId, "workspace.move", {
        workspace_id: decision.workspace_id,
        insert_index: decision.insert_index,
      });
    },
    onDragEnd: () => {
      setWsDrag(null);
      setWsDrop(null);
    },
  });

  const grouped = !searching && machines.length > 1;
  const activeWorkspaceId = view.workspace?.workspace_id ?? null;
  const activeMachineId = view.workspace
    ? routeMachine
    : null;

  const newWorkspaceOn = (machineId: string) => {
    void newWorkspace(machineId);
  };

  // Settings → General "Confirm before closing workspace" (issue #85):
  // workspaces that still have panes ask first; empty ones close directly.
  const requestClose = (machine: MachineInfo, workspace: WorkspaceInfo) => {
    if (getGeneralSettings().confirmCloseWorkspace && workspace.pane_count > 0) {
      setConfirmClose({ machine: machine.id, workspace });
      return;
    }
    void callRpc(machine.id, "workspace.close", { workspace_id: workspace.workspace_id });
  };

  const onSearchKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Escape") setQuery("");
  };

  const totalWorkspaces = machines.reduce(
    (n, m) => n + (workspacesByMachine.get(m.id)?.length ?? 0),
    0,
  );
  // AC-005: before every live machine's first snapshot arrives, an empty
  // list means "not loaded yet" — never render the empty state then.
  const snapshotsPending = awaitingFirstSnapshots(machines, bridge.snapshots);

  // Agents shelves (issue #151, info-architecture.md §6): every agent
  // across live machines partitioned into Attention/Working/Done/Idle —
  // a T3 settle/inbox-style presentation over herdr AgentStatus, which
  // stays the only status source. Hidden while searching and on stale
  // machines whose snapshot is last-known state.
  const agentEntries = useMemo(
    () => collectAgentEntries(machines, bridge.snapshots, machineStale, branchIndex),
    [machines, bridge.snapshots, branchIndex],
  );

  // User-side settle/snooze overlay (#173 → ADR-0011): the host's
  // rebuildup.inbox plugin owns organize state; this store only projects
  // it into the AgentOrganizeMap partitionAgents consumes. Plugin-sourced
  // records carry seq=MAX so the plugin's own generation/expiry
  // resolution is authoritative — the client never re-derives it.
  const inboxOrganizeMap = useInboxOrganize();
  const inboxStates = useInboxStates();
  // Machines without a usable snapshot cannot resolve organize records —
  // partitionAgents carries their records through instead of pruning them
  // on absent data (app start before the first snapshot would otherwise
  // wipe every settle/snooze). `null` while the machine list itself has
  // not loaded: nothing can be resolved yet.
  const unresolvedAgentMachines = useMemo(() => {
    const set = new Set<string>();
    for (const m of machines) {
      if (machineStale(m) || bridge.snapshots[m.id] === undefined) set.add(m.id);
    }
    return set;
  }, [machines, bridge.snapshots]);
  const agentPartition = useMemo(
    () =>
      partitionAgents(
        agentEntries,
        inboxOrganizeMap,
        machines.length === 0 ? null : unresolvedAgentMachines,
      ),
    [agentEntries, inboxOrganizeMap, machines.length, unresolvedAgentMachines],
  );
  const agentSections = agentPartition.sections;
  // Every section is a collapsible shelf (issue #211): the whole Agents
  // region docks at the sidebar bottom — inline at the end of the scroll
  // list below md, in the pinned dock at md and up.
  const hasAgentEntries = AGENT_SECTIONS.some(
    (section) => agentSections[section].length > 0,
  );
  const renderAgentRow = (
    entry: AgentListEntry,
    shelf?: "settled" | "snoozed",
    className?: string,
  ) => {
    const inboxState = inboxStates.get(entry.machine.id);
    const organizeRecord =
      shelf !== undefined
        ? inboxOrganizeMap[agentOrganizeKey(entry.machine.id, entry.agent.pane_id)]
        : undefined;
    return (
      <li key={`${entry.machine.id}:${entry.agent.pane_id}`} className={cn("list-none", className)}>
        <AgentRow
          entry={entry}
          multiMachine={machines.length > 1}
          showPaneId={(agentSignatureCounts.get(agentRowSignature(entry)) ?? 0) > 1}
          pane={entry.pane}
          shelf={shelf}
          inboxReady={inboxState?.status.kind === "ready"}
          inboxReason={
            inboxState?.status.kind === "unavailable" ? inboxState.status.reason : undefined
          }
          snoozedUntil={organizeRecord?.until}
          onDetails={(e, p) => {
            // Issue #922: local-machine rows dock the agent-details
            // surface in that workspace's panel scope; remote machines
            // keep the dialog (no cross-machine panel scope exists).
            if (e.machine.id === routeMachine) {
              openSurface(`${e.machine.id}\n${p.workspace_id}`, {
                id: `agent-details:${p.pane_id}`,
                kind: "agent-details",
                paneId: p.pane_id,
              });
            } else {
              setAgentDetails({ machine: e.machine.id, pane: p });
            }
          }}
          onOrganize={organizeAgent}
        />
      </li>
    );
  };

  // Organize mutations go to the host's inbox plugin (ADR-0011); the
  // projection refreshes from the plugin's own `list` — the client never
  // writes organize state itself.
  const organizeAgent = (
    entry: AgentListEntry,
    action: AgentOrganizeAction,
    snoozeSpec?: string,
  ) => {
    void inboxOrganize(entry.machine.id, entry.agent.pane_id, action, snoozeSpec);
  };

  // Rows that would render identically get a pane-id disambiguator
  // (issue #165): count agentRowSignature across section membership —
  // disclosure paging must not change a row's content as it reveals
  // (issue #389), so hidden rows still count toward ambiguity.
  const visibleAgentEntries = useMemo(
    () => AGENT_SECTIONS.flatMap((section) => agentSections[section]),
    [agentSections],
  );
  const agentSignatureCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const entry of visibleAgentEntries) {
      const key = agentRowSignature(entry);
      counts.set(key, (counts.get(key) ?? 0) + 1);
    }
    return counts;
  }, [visibleAgentEntries]);

  // Shelf expansion persists per section like T3's shelf toggles
  // (issue #211): Attention defaults expanded so blocked agents are never
  // hidden; the other five default collapsed, matching T3's
  // useLocalStorage(..., false) defaults (Sidebar.tsx).
  const [agentShelves, setAgentShelves] = useState<
    Record<AgentSection, boolean>
  >(() => {
    const initial = {} as Record<AgentSection, boolean>;
    for (const section of COLLAPSIBLE_AGENT_SECTIONS) {
      initial[section] =
        getLocalStorageBoolean(`herdr-t3:sidebar:agents:${section}`) ??
        section === "attention";
    }
    return initial;
  });
  const toggleAgentShelf = (section: AgentSection) => {
    setAgentShelves((prev) => {
      const next = { ...prev, [section]: !prev[section] };
      setLocalStorageBoolean(`herdr-t3:sidebar:agents:${section}`, next[section]);
      return next;
    });
  };
  // Progressive disclosure inside expanded shelves (issue #389): capped
  // sections start at their initial window (agentShelfInitialLimit —
  // Working opens at 4 per issue #418) and each "Show N more" adds a
  // page (agentShelfPage). Session-scoped like T3's settledTail —
  // not persisted; collapsing the shelf resets nothing because the count
  // only matters while expanded.
  const [agentShelfLimits, setAgentShelfLimits] = useState<
    Record<AgentSection, number>
  >(() => {
    const initial = {} as Record<AgentSection, number>;
    for (const section of AGENT_SECTIONS) {
      initial[section] = agentShelfInitialLimit(section);
    }
    return initial;
  });
  const showMoreShelfRows = (section: AgentSection) => {
    setAgentShelfLimits((prev) => ({
      ...prev,
      [section]: prev[section] + agentShelfPage(section),
    }));
  };
  // The route-selected agent (T3 `routeThreadOnly`): the agent whose pane
  // is focused in the routed workspace's active tab. Collapsed shelves
  // keep this one row reachable; capped shelves never hide it behind the
  // disclosure either.
  const routeAgentKey = useMemo(() => {
    const paneId = view.focusedPane?.pane_id;
    if (!view.workspace || paneId === undefined) return null;
    const entry = agentEntries.find(
      (e) => e.machine.id === routeMachine && e.agent.pane_id === paneId,
    );
    return entry ? agentShelfEntryKey(entry) : null;
  }, [agentEntries, routeMachine, view.workspace, view.focusedPane]);
  const [agentDetails, setAgentDetails] = useState<{
    machine: string;
    pane: PaneInfo;
  } | null>(null);

  // FLIP motion for agent rows (issue #151, Sidebar.motion.ts port):
  // rows animate on add/move/remove and section collapse, keyed on the
  // rendered membership+order so unrelated renders do not re-measure.
  // Two list shapes exist — the <md inline shelves share one <ul> inside
  // the sidebar scroll, while the md+ dock gives every expanded shelf its
  // own scroll container so headers never scroll away (issue #418). Each
  // dock <ul> gets its own motion instance since only one layout is
  // visible at a time.
  const agentsMotionRef = useRef<ReturnType<typeof createSidebarListMotion> | null>(null);
  const agentsDockMotionRefs = useRef(
    new Map<AgentSection, ReturnType<typeof createSidebarListMotion>>(),
  );
  const attachAgentsList = useCallback((node: HTMLUListElement | null) => {
    agentsMotionRef.current?.dispose();
    agentsMotionRef.current = node ? createSidebarListMotion(node) : null;
    agentsMotionRef.current?.update(false);
  }, []);
  // Stable per-section ref callbacks (created once) so React does not
  // detach/reattach — and recreate motion — on every render.
  const agentsDockAttaches = useMemo(() => {
    const attaches = {} as Record<
      AgentSection,
      (node: HTMLUListElement | null) => void
    >;
    for (const section of AGENT_SECTIONS) {
      attaches[section] = (node) => {
        const motions = agentsDockMotionRefs.current;
        motions.get(section)?.dispose();
        if (node) motions.set(section, createSidebarListMotion(node));
        else motions.delete(section);
        motions.get(section)?.update(false);
      };
    }
    return attaches;
  }, []);
  const agentsLayoutKey = useMemo(() => {
    if (agentEntries.length === 0) return "";
    return AGENT_SECTIONS.map(
      (section) =>
        `${section}:${agentShelves[section] ? 1 : 0}:${agentShelfLimits[section]}:` +
        agentSections[section]
          .map(
            (e) =>
              `${e.machine.id}:${e.agent.pane_id}:${e.agent.agent_status}:${e.agent.state_change_seq ?? e.agent.revision}`,
          )
          .join(","),
    ).join("|");
  }, [agentEntries.length, agentSections, agentShelves, agentShelfLimits]);
  useLayoutEffect(() => {
    agentsMotionRef.current?.update(true);
    for (const motion of agentsDockMotionRefs.current.values()) {
      motion.update(true);
    }
  }, [agentsLayoutKey]);

  // FLIP motion for workspace rows (issue #154): same Sidebar.motion.ts
  // port as the agents list — rows animate on add/remove/reorder/collapse.
  // The key covers membership and order per machine plus folder collapse
  // and search filtering, so unrelated snapshot churn does not re-measure.
  const workspacesMotionRef = useRef<ReturnType<typeof createSidebarListMotion> | null>(null);
  const attachWorkspacesList = useCallback((node: HTMLUListElement | null) => {
    workspacesMotionRef.current?.dispose();
    workspacesMotionRef.current = node ? createSidebarListMotion(node) : null;
    workspacesMotionRef.current?.update(false);
  }, []);
  const workspacesLayoutKey = useMemo(() => {
    if (searching) {
      return filtered.map((f) => `${f.machine.id}:${f.workspace.workspace_id}`).join("|");
    }
    return machines
      .map((m) => {
        const ids = (workspacesByMachine.get(m.id) ?? []).map((w) => w.workspace_id);
        return `${m.id}${collapsedMachines[m.id] ? ":c" : ""}:${ids.join(",")}`;
      })
      .join("|");
  }, [searching, filtered, machines, workspacesByMachine, collapsedMachines]);
  useLayoutEffect(() => {
    workspacesMotionRef.current?.update(true);
  }, [workspacesLayoutKey]);

  // Disclosure header shared by the inline and dock shelf renderers.
  // Attention keeps its warning tint through the header tone — the role
  // the old always-visible AgentSectionLabel played.
  const agentShelfHeader = (
    section: AgentSection,
    count: number,
    expanded: boolean,
  ) => (
    <CollapsibleSectionHeader
      chevron="leading"
      expanded={expanded}
      onClick={() => toggleAgentShelf(section)}
      tone={section === "attention" ? "warning" : "muted"}
      accessory={<span className="font-normal tabular-nums">{count}</span>}
    >
      {AGENT_SECTION_LABELS[section]}
    </CollapsibleSectionHeader>
  );

  // One shelf block shared by the <md inline list — disclosure header +
  // expanded rows inside the sidebar's single scroll region.
  const renderAgentShelf = (section: AgentSection) => {
    const list = agentSections[section];
    if (list.length === 0) return null;
    const expanded = agentShelves[section];
    const shelfKind =
      section === "settled" || section === "snoozed" ? section : undefined;
    // Progressive disclosure (issue #389): collapsed shelves keep only
    // the route-selected row; expanded capped shelves show their initial
    // window (+ pages) with the route row pinned. Attention is uncapped —
    // blocked agents are never hidden.
    const capped = !UNCAPPED_AGENT_SECTIONS.includes(section);
    const { visible, hidden } = shelfRows(
      list,
      expanded,
      capped ? agentShelfLimits[section] : null,
      routeAgentKey,
    );
    return (
      <Fragment key={section}>
        <li className="list-none">
          {agentShelfHeader(section, list.length, expanded)}
        </li>
        {visible.map((entry) => renderAgentRow(entry, shelfKind))}
        {expanded && hidden > 0 ? (
          <li className="list-none">
            <ShowMoreButton
              remaining={Math.min(hidden, agentShelfPage(section))}
              onToggle={() => showMoreShelfRows(section)}
              className="h-9"
            />
          </li>
        ) : null}
      </Fragment>
    );
  };

  // Dock variant (md+, issue #418): the toggle/count header sits outside
  // the row list's scroll container, so scrolling Working rows never
  // carries the Working toggle away. Each expanded shelf's <ul> scrolls
  // independently inside the dock's shared max-height — headers of every
  // shelf stay reachable while the lists divide the available space.
  const renderAgentShelfDock = (section: AgentSection) => {
    const list = agentSections[section];
    if (list.length === 0) return null;
    const expanded = agentShelves[section];
    const shelfKind =
      section === "settled" || section === "snoozed" ? section : undefined;
    const capped = !UNCAPPED_AGENT_SECTIONS.includes(section);
    const { visible, hidden } = shelfRows(
      list,
      expanded,
      capped ? agentShelfLimits[section] : null,
      routeAgentKey,
    );
    return (
      <div key={section} className="flex min-h-0 flex-col">
        <div className="shrink-0">
          {agentShelfHeader(section, list.length, expanded)}
        </div>
        {visible.length > 0 ? (
          <ul
            ref={agentsDockAttaches[section]}
            className="flex min-h-0 flex-col gap-px overflow-y-auto"
            role="list"
          >
            {visible.map((entry) => renderAgentRow(entry, shelfKind))}
            {expanded && hidden > 0 ? (
              <li className="list-none">
                <ShowMoreButton
                  remaining={Math.min(hidden, agentShelfPage(section))}
                  onToggle={() => showMoreShelfRows(section)}
                  className="h-9"
                />
              </li>
            ) : null}
          </ul>
        ) : null}
      </div>
    );
  };

  return (
    <>
    <SidebarContent
      fixedHeader={
        // The hairline separates the sticky search row from scrolled
        // content — without it a mid-scroll cut leaves rows looking
        // orphaned directly under the search field (issue #204 review).
        <>
        <SidebarGroup className="z-[1]">
          <div className="flex items-center gap-1">
            <div className="flex h-8 min-w-0 flex-1 items-center gap-2 rounded-md px-2 py-1.5 text-sm font-medium text-sidebar-muted-foreground hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-within:bg-sidebar-row-hover focus-within:text-sidebar-foreground focus-within:ring-1 focus-within:ring-inset focus-within:ring-ring/70">
              <SearchIcon className="size-4 shrink-0 text-(--sidebar-icon-color)" />
              <SidebarInput
                nativeInput
                type="search"
                value={query}
                onChange={(e) => setQuery(e.currentTarget.value)}
                onKeyDown={onSearchKeyDown}
                placeholder="Search"
                aria-label="Search workspaces"
                className="min-w-0 flex-1"
              />
              {searching ? (
                <Button
                  type="button"
                  size="icon-micro"
                  variant="ghost-muted"
                  className="shrink-0"
                  aria-label="Clear workspace search"
                  onClick={() => setQuery("")}
                >
                  <XIcon className="size-3" />
                </Button>
              ) : null}
            </div>
            <div className="flex shrink-0 items-center">
              <SidebarHeaderIconButton
                label="New workspace"
                onClick={() => {
                  const target =
                    machines.find((m) => m.status === "online") ??
                    machines.find((m) => m.id === LOCAL_MACHINE) ??
                    machines[0];
                  if (target) newWorkspaceOn(target.id);
                }}
              >
                <SquarePenIcon />
              </SidebarHeaderIconButton>
            </div>
          </div>
        </SidebarGroup>
        <div aria-hidden className="h-px w-full bg-sidebar-border/60" />
        </>
      }
    >
      <SidebarGroup className="flex-1" role="presentation">
        {bridge.connection !== "open" ? (
          <p className="px-2 py-2 text-center text-2xs text-sidebar-muted-foreground">
            {bridge.connection === "connecting" ? "Connecting to herdr…" : "Bridge disconnected — retrying…"}
          </p>
        ) : null}
        {searching && filtered.length === 0 ? (
          <p className="px-2 py-6 text-center text-xs text-sidebar-muted-foreground">
            No workspaces found
          </p>
        ) : null}
        {!searching &&
        totalWorkspaces === 0 &&
        bridge.connection === "open" &&
        !snapshotsPending ? (
          <div className="flex flex-col items-center gap-2 px-2 py-6 text-center text-xs text-muted-foreground/70">
            <span>No workspaces yet</span>
            {/* oxlint-disable-next-line herdr-t3/no-raw-control -- ported T3 empty-state CTA; custom row chrome */}
            <button
              type="button"
              onClick={() => {
                const target = machines[0];
                if (target) newWorkspaceOn(target.id);
              }}
              className="inline-flex cursor-pointer items-center gap-1.5 rounded-md border border-sidebar-border px-2.5 py-1 text-2xs font-medium text-sidebar-muted-foreground transition-colors hover:bg-sidebar-row-hover hover:text-sidebar-foreground"
            >
              <PlusIcon className="-mx-0.5 size-3" />
              New workspace
            </button>
          </div>
        ) : null}
        <ul ref={attachWorkspacesList} className="relative flex flex-col gap-px" role="list">
          {grouped
            ? machines.map((machine) => {
                const workspaces = workspacesByMachine.get(machine.id) ?? [];
                const collapsed = collapsedMachines[machine.id] ?? false;
                return (
                  <Fragment key={machine.id}>
                    <MachineFolderHeader
                      machine={machine}
                      count={workspaces.length}
                      collapsed={collapsed}
                      onToggle={() =>
                        setCollapsedMachines((prev) => ({
                          ...prev,
                          [machine.id]: !collapsed,
                        }))
                      }
                      onNewWorkspace={() => newWorkspaceOn(machine.id)}
                    />
                    {!collapsed
                      ? workspaces.map((ws, wsIndex) => {
                          const orderedIds = workspaces.map((w) => w.workspace_id);
                          const key = `${machine.id}:${ws.workspace_id}`;
                          const dropSide = wsDrop?.key === key ? wsDrop.side : null;
                          return (
                            <li
                              key={ws.workspace_id}
                              className={cn(
                                "relative list-none",
                                wsDrag?.machine === machine.id &&
                                  wsDrag.id === ws.workspace_id &&
                                  "opacity-60",
                              )}
                              {...wsDragProps(
                                machine.id,
                                ws.workspace_id,
                                orderedIds,
                                wsIndex,
                                key,
                              )}
                            >
                              {dropSide ? (
                                <span
                                  className={cn(
                                    "absolute left-0 top-0 h-0.5 w-full bg-primary",
                                    dropSide === "after" && "top-auto bottom-0",
                                  )}
                                />
                              ) : null}
                              <WorkspaceRow
                              machine={machine}
                              workspace={ws}
                              stale={staleMachines.has(machine.id)}
                              isActive={
                                ws.workspace_id === activeWorkspaceId &&
                                machine.id === activeMachineId
                              }
                              inFolder
                              onNewWorkspace={() => newWorkspaceOn(machine.id)}
                              onRename={(target, machineId) =>
                                setRename({ target, machine: machineId })
                              }
                              onClose={() => requestClose(machine, ws)}
                              />
                            </li>
                          );
                        })
                      : null}
                  </Fragment>
                );
              })
            : filtered.map(({ machine, workspace }) => {
                const key = `${machine.id}:${workspace.workspace_id}`;
                const orderedIds = flatIdsByMachine.get(machine.id) ?? [];
                const wsIndex = orderedIds.indexOf(workspace.workspace_id);
                const dropSide = wsDrop?.key === key ? wsDrop.side : null;
                return (
                  <li
                    key={key}
                    className={cn(
                      "relative list-none",
                      wsDrag?.machine === machine.id &&
                        wsDrag.id === workspace.workspace_id &&
                        "opacity-60",
                    )}
                    {...wsDragProps(
                      machine.id,
                      workspace.workspace_id,
                      orderedIds,
                      wsIndex,
                      key,
                    )}
                  >
                    {dropSide ? (
                      <span
                        className={cn(
                          "absolute left-0 top-0 h-0.5 w-full bg-primary",
                          dropSide === "after" && "top-auto bottom-0",
                        )}
                      />
                    ) : null}
                    <WorkspaceRow
                      machine={machine}
                      workspace={workspace}
                      stale={staleMachines.has(machine.id)}
                      isActive={
                        workspace.workspace_id === activeWorkspaceId &&
                        machine.id === activeMachineId
                      }
                      onNewWorkspace={() => newWorkspaceOn(machine.id)}
                      onRename={(target, machineId) =>
                        setRename({ target, machine: machineId })
                      }
                      onClose={() => requestClose(machine, workspace)}
                    />
                  </li>
                );
              })}
        </ul>
      </SidebarGroup>
      {!searching && hasAgentEntries ? (
        // Below md the pinned dock would starve the list on short sheets
        // (issue #204 review): every shelf renders inline at the end of
        // this scroll list instead, so the whole agents region scrolls
        // as one (issue #211).
        <div className="mt-1 border-t border-sidebar-border/60 pt-1 md:hidden">
        <SidebarGroup>
          <ul ref={attachAgentsList} className="relative flex flex-col gap-px" role="list">
            {AGENT_SECTIONS.map(renderAgentShelf)}
          </ul>
        </SidebarGroup>
        </div>
      ) : null}
      <RenameDialog
        target={rename?.target ?? null}
        machine={rename?.machine ?? LOCAL_MACHINE}
        onClose={() => setRename(null)}
      />
      <PaneDetailsDialog
        pane={agentDetails?.pane ?? null}
        machine={agentDetails?.machine ?? LOCAL_MACHINE}
        onClose={() => setAgentDetails(null)}
      />
      <Dialog open={confirmClose !== null} onOpenChange={(open) => !open && setConfirmClose(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Close workspace</DialogTitle>
            <DialogDescription>
              “{confirmClose ? workspaceTitle(confirmClose.workspace) : ""}” still has{" "}
              {confirmClose?.workspace.pane_count ?? 0} pane
              {(confirmClose?.workspace.pane_count ?? 0) === 1 ? "" : "s"}. Closing it ends those
              sessions on the machine.
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button size="sm" variant="ghost" onClick={() => setConfirmClose(null)}>
              Cancel
            </Button>
            <Button
              size="sm"
              variant="destructive"
              onClick={() => {
                const pending = confirmClose;
                setConfirmClose(null);
                if (pending) {
                  void callRpc(pending.machine, "workspace.close", {
                    workspace_id: pending.workspace.workspace_id,
                  });
                }
              }}
            >
              Close workspace
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </SidebarContent>
      {/* Pinned shelf dock (issues #204/#211/#418): every Agents section
          is a collapsible shelf whose header stays visible above the
          footer regardless of how long the workspace list grows. Each
          expanded shelf's rows scroll inside their own container so the
          toggles never scroll away; the lists share the dock's
          max-height. */}
      {!searching && hasAgentEntries ? (
        <div className="hidden max-h-[45%] shrink-0 flex-col border-t border-sidebar-border px-(--sidebar-content-inset) pb-(--sidebar-content-inset) pt-1 md:flex">
          {AGENT_SECTIONS.map(renderAgentShelfDock)}
        </div>
      ) : null}
    </>
  );
}

/* ------------------------------------------------------------------ */
/* Story-harness fixture (issue #939, ui.sidebar capability)          */
/*                                                                    */
/* Mounts the real sidebar chrome and row components — WorkspaceRow, */
/* AgentRow, MachineFolderHeader, CollapsibleSectionHeader,           */
/* ShowMoreButton, SidebarChromeHeader/Footer — over prop-driven     */
/* machines/snapshots run through the same collectAgentEntries /      */
/* partitionAgents / shelfRows projections the live body uses. The   */
/* real WorkspaceSidebarBody is bridge-coupled (useBridgeState, rpc,  */
/* drag-reorder, rename/close/settings dialogs, FLIP motion, mobile  */
/* inline shelves, context menus, branch index, localStorage shelf   */
/* persistence), so the fixture reproduces its *rendered composition */
/* with those concerns stubbed — same pattern as PaneGridFixture.    */
/* ------------------------------------------------------------------ */

export interface SidebarFixtureProps {
  /** Machine list (sorted by machineListOf order is NOT applied — pass
      display order directly; local-first ordering is bridge concern). */
  machines?: MachineInfo[];
  /** machine id -> SessionSnapshot (the bridge.snapshots shape). */
  snapshots?: Record<string, SessionSnapshot>;
  /** Bridge connection state for the disconnected/search-empty notes. */
  connection?: "open" | "connecting" | "closed";
  /** Search field value (static — filtering still applies). */
  query?: string;
  /** Collapsed machine-folder ids. */
  collapsedMachines?: string[];
  /** Route-selected workspace (row active state). */
  activeWorkspaceId?: string | null;
  activeMachineId?: string | null;
  /** Route-selected agent pane id (collapsed/capped shelf pinning). */
  routePaneId?: string | null;
  /** Agent-shelf expanded overrides; defaults match the app's
      localStorage defaults (attention expanded, the rest collapsed). */
  shelves?: Partial<Record<AgentSection, boolean>>;
  /** Inbox plugin readiness for organize menu gating. */
  inboxReady?: boolean;
  /** User-organize map feeding partitionAgents + snoozed-until meta. */
  organize?: AgentOrganizeMap;
  /** Sidebar pixel width (--sidebar-width). */
  width?: number;
  isElectron?: boolean;
}

export function SidebarFixture({
  machines = [],
  snapshots = {},
  connection = "open",
  query = "",
  collapsedMachines = [],
  activeWorkspaceId = null,
  activeMachineId = null,
  routePaneId = null,
  shelves = {},
  inboxReady = true,
  organize = {},
  width = 260,
  isElectron = true,
}: SidebarFixtureProps) {
  const noop = () => {};
  const searching = query.trim().length > 0;

  // Same derivations as WorkspaceSidebarBody, minus bridge/live-only
  // inputs (branch index, inbox states, route workspace).
  const workspacesByMachine = new Map<string, WorkspaceInfo[]>();
  for (const m of machines) {
    workspacesByMachine.set(
      m.id,
      m.enabled === false ? [] : (snapshots[m.id]?.workspaces ?? []),
    );
  }
  const filtered = (() => {
    const q = query.trim().toLowerCase();
    const all: { machine: MachineInfo; workspace: WorkspaceInfo }[] = [];
    for (const m of machines) {
      for (const ws of workspacesByMachine.get(m.id) ?? []) {
        if (
          !q ||
          workspaceTitle(ws).toLowerCase().includes(q) ||
          ws.workspace_id.toLowerCase().includes(q)
        ) {
          all.push({ machine: m, workspace: ws });
        }
      }
    }
    return all;
  })();
  const grouped = !searching && machines.length > 1;
  const totalWorkspaces = machines.reduce(
    (n, m) => n + (workspacesByMachine.get(m.id)?.length ?? 0),
    0,
  );
  const snapshotsPending = awaitingFirstSnapshots(machines, snapshots);
  const collapsedSet = new Set(collapsedMachines);

  const agentEntries = collectAgentEntries(machines, snapshots, machineStale, new Map());
  const unresolvedAgentMachines = new Set<string>();
  for (const m of machines) {
    if (machineStale(m) || snapshots[m.id] === undefined) unresolvedAgentMachines.add(m.id);
  }
  const agentPartition = partitionAgents(
    agentEntries,
    organize,
    machines.length === 0 ? null : unresolvedAgentMachines,
  );
  const agentSections = agentPartition.sections;
  const hasAgentEntries = AGENT_SECTIONS.some((s) => agentSections[s].length > 0);
  const agentSignatureCounts = new Map<string, number>();
  for (const entry of AGENT_SECTIONS.flatMap((s) => agentSections[s])) {
    const key = agentRowSignature(entry);
    agentSignatureCounts.set(key, (agentSignatureCounts.get(key) ?? 0) + 1);
  }
  const routeAgentKey = (() => {
    if (!routePaneId || !activeMachineId) return null;
    const entry = agentEntries.find(
      (e) => e.machine.id === activeMachineId && e.agent.pane_id === routePaneId,
    );
    return entry ? agentShelfEntryKey(entry) : null;
  })();
  const shelfExpanded = (section: AgentSection) =>
    shelves[section] ?? section === "attention";
  const renderFixtureAgentRow = (
    entry: AgentListEntry,
    shelf?: "settled" | "snoozed",
  ) => {
    const organizeRecord =
      shelf !== undefined
        ? organize[agentOrganizeKey(entry.machine.id, entry.agent.pane_id)]
        : undefined;
    return (
      <AgentRow
        key={`${entry.machine.id}:${entry.agent.pane_id}`}
        entry={entry}
        multiMachine={machines.length > 1}
        showPaneId={(agentSignatureCounts.get(agentRowSignature(entry)) ?? 0) > 1}
        pane={entry.pane}
        shelf={shelf}
        inboxReady={inboxReady}
        snoozedUntil={organizeRecord?.until}
        onDetails={noop}
        onOrganize={noop}
      />
    );
  };
  const fixtureShelfHeader = (section: AgentSection, count: number, expanded: boolean) => (
    <CollapsibleSectionHeader
      chevron="leading"
      expanded={expanded}
      onClick={noop}
      tone={section === "attention" ? "warning" : "muted"}
      accessory={<span className="font-normal tabular-nums">{count}</span>}
    >
      {AGENT_SECTION_LABELS[section]}
    </CollapsibleSectionHeader>
  );
  const fixtureShelfDock = (section: AgentSection) => {
    const list = agentSections[section];
    if (list.length === 0) return null;
    const expanded = shelfExpanded(section);
    const shelfKind = section === "settled" || section === "snoozed" ? section : undefined;
    const capped = !UNCAPPED_AGENT_SECTIONS.includes(section);
    const { visible, hidden } = shelfRows(
      list,
      expanded,
      capped ? agentShelfInitialLimit(section) : null,
      routeAgentKey,
    );
    return (
      <div key={section} className="flex min-h-0 flex-col">
        <div className="shrink-0">
          {fixtureShelfHeader(section, list.length, expanded)}
        </div>
        {visible.length > 0 ? (
          <ul className="flex min-h-0 flex-col gap-px overflow-y-auto" role="list">
            {visible.map((entry) => (
              <li key={agentShelfEntryKey(entry)} className="list-none">
                {renderFixtureAgentRow(entry, shelfKind)}
              </li>
            ))}
            {expanded && hidden > 0 ? (
              <li className="list-none">
                <ShowMoreButton
                  remaining={Math.min(hidden, agentShelfPage(section))}
                  onToggle={noop}
                  className="h-9"
                />
              </li>
            ) : null}
          </ul>
        ) : null}
      </div>
    );
  };

  const workspaceRow = (
    machine: MachineInfo,
    ws: WorkspaceInfo,
    inFolder: boolean,
  ) => (
    <WorkspaceRow
      machine={machine}
      workspace={ws}
      stale={machineStale(machine)}
      isActive={ws.workspace_id === activeWorkspaceId && machine.id === activeMachineId}
      inFolder={inFolder}
      onNewWorkspace={noop}
      onRename={noop}
      onClose={noop}
    />
  );

  return (
    <SidebarProvider style={{ "--sidebar-width": `${width}px` } as CSSProperties}>
      <Sidebar
        side="left"
        collapsible="offcanvas"
        role="navigation"
        aria-label="Workspaces"
        resizable={false}
      >
        <SidebarChromeHeader isElectron={isElectron} />
        <SidebarContent
          fixedHeader={
            <>
              <SidebarGroup className="z-[1]">
                <div className="flex items-center gap-1">
                  <div className="flex h-8 min-w-0 flex-1 items-center gap-2 rounded-md px-2 py-1.5 text-sm font-medium text-sidebar-muted-foreground hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-within:bg-sidebar-row-hover focus-within:text-sidebar-foreground focus-within:ring-1 focus-within:ring-inset focus-within:ring-ring/70">
                    <SearchIcon className="size-4 shrink-0 text-(--sidebar-icon-color)" />
                    <SidebarInput
                      nativeInput
                      type="search"
                      value={query}
                      onChange={noop}
                      placeholder="Search"
                      aria-label="Search workspaces"
                      className="min-w-0 flex-1"
                    />
                    {searching ? (
                      <Button
                        type="button"
                        size="icon-micro"
                        variant="ghost-muted"
                        className="shrink-0"
                        aria-label="Clear workspace search"
                        onClick={noop}
                      >
                        <XIcon className="size-3" />
                      </Button>
                    ) : null}
                  </div>
                  <div className="flex shrink-0 items-center">
                    <SidebarHeaderIconButton label="New workspace" onClick={noop}>
                      <SquarePenIcon />
                    </SidebarHeaderIconButton>
                  </div>
                </div>
              </SidebarGroup>
              <div aria-hidden className="h-px w-full bg-sidebar-border/60" />
            </>
          }
        >
          <SidebarGroup className="flex-1" role="presentation">
            {connection !== "open" ? (
              <p className="px-2 py-2 text-center text-2xs text-sidebar-muted-foreground">
                {connection === "connecting"
                  ? "Connecting to herdr…"
                  : "Bridge disconnected — retrying…"}
              </p>
            ) : null}
            {searching && filtered.length === 0 ? (
              <p className="px-2 py-6 text-center text-xs text-sidebar-muted-foreground">
                No workspaces found
              </p>
            ) : null}
            {!searching &&
            totalWorkspaces === 0 &&
            connection === "open" &&
            !snapshotsPending ? (
              <div className="flex flex-col items-center gap-2 px-2 py-6 text-center text-xs text-muted-foreground/70">
                <span>No workspaces yet</span>
                {/* oxlint-disable-next-line herdr-t3/no-raw-control -- ported T3 empty-state CTA; custom row chrome */}
                <button
                  type="button"
                  onClick={noop}
                  className="inline-flex cursor-pointer items-center gap-1.5 rounded-md border border-sidebar-border px-2.5 py-1 text-2xs font-medium text-sidebar-muted-foreground transition-colors hover:bg-sidebar-row-hover hover:text-sidebar-foreground"
                >
                  <PlusIcon className="-mx-0.5 size-3" />
                  New workspace
                </button>
              </div>
            ) : null}
            <ul className="relative flex flex-col gap-px" role="list">
              {grouped
                ? machines.map((machine) => {
                    const workspaces = workspacesByMachine.get(machine.id) ?? [];
                    const collapsed = collapsedSet.has(machine.id);
                    return (
                      <Fragment key={machine.id}>
                        <MachineFolderHeader
                          machine={machine}
                          count={workspaces.length}
                          collapsed={collapsed}
                          onToggle={noop}
                          onNewWorkspace={noop}
                        />
                        {!collapsed
                          ? workspaces.map((ws) => (
                              <li key={ws.workspace_id} className="list-none">
                                {workspaceRow(machine, ws, true)}
                              </li>
                            ))
                          : null}
                      </Fragment>
                    );
                  })
                : filtered.map(({ machine, workspace: ws }) => (
                    <li key={`${machine.id}:${ws.workspace_id}`} className="list-none">
                      {workspaceRow(machine, ws, false)}
                    </li>
                  ))}
            </ul>
          </SidebarGroup>
        </SidebarContent>
        {!searching && hasAgentEntries ? (
          <div className="hidden max-h-[45%] shrink-0 flex-col border-t border-sidebar-border px-(--sidebar-content-inset) pb-(--sidebar-content-inset) pt-1 md:flex">
            {AGENT_SECTIONS.map(fixtureShelfDock)}
          </div>
        ) : null}
        <SidebarChromeFooter />
      </Sidebar>
    </SidebarProvider>
  );
}
