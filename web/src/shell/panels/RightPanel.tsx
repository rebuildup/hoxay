/*
 * Docked right panel (issue #333): T3 Code's ChatRightPanel /
 * RightPanelTabs / RightPanelSheet pattern adapted to hoxay's
 * workspace scope. Plugin surfaces (Source Control, Projects, Project
 * Scripts, Checkpoints, Worktrees) live here as tabs beside the
 * workspace canvas — never modal — so terminal input and scroll stay
 * live while a surface is open.
 *
 * T3 sources: apps/web/src/components/chat/ChatRightPanel.tsx,
 * components/RightPanelTabs.tsx, components/RightPanelSheet.tsx,
 * components/preview/RightPanelResizeHandle.tsx,
 * hooks/usePreviewPanelInlineSize.ts, rightPanelLayout.ts.
 * Local changes: workspace scope instead of thread scope; surface set is
 * herdr's plugin surfaces; HTML5 drag reorder matches the header tab
 * strip instead of dnd-kit; narrow layout reuses ui/sheet.
 */
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type DragEvent,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import {
  ArrowLeftRightIcon,
  BotIcon,
  CalendarClockIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  FolderGit2Icon,
  FolderKanbanIcon,
  GitBranchIcon,
  HistoryIcon,
  InfoIcon,
  GaugeIcon,
  KeyRoundIcon,
  LayersIcon,
  MessagesSquareIcon,
  PackageIcon,
  PanelLeftCloseIcon,
  PlugIcon,
  ServerIcon,
  SparklesIcon,
  PlusIcon,
  SquarePlayIcon,
  XIcon,
} from "lucide-react";

import { cn } from "~/lib/prefs/shared.ts";
import { isElectron } from "~/lib/client/env.ts";
import { useMediaQuery } from "~/hooks/useMediaQuery";
import { observeResize } from "~/lib/desktop/resize.ts";
import { getLocalStorageNumber, setLocalStorageNumber } from "~/lib/client/localStorage.ts";
import { Button } from "~/components/ui/actions/button.tsx";
import {
  Menu,
  MenuItem,
  MenuPopup,
  MenuTrigger,
} from "~/components/ui/overlays/menu.tsx";
import { ScrollArea } from "~/components/ui/layout/scroll-area.tsx";
import { Sheet, SheetHeader, SheetPopup, SheetTitle } from "~/components/ui/overlays/sheet.tsx";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/overlays/tooltip.tsx";
import { paneTitle } from "~/lib/model/workspace.ts";
import type { AgentInfo, PaneInfo, WorkspaceInfo } from "../../../../shared/protocol.ts";
import { AgentDetailsSurface } from "~/components/plugins/agents/AgentDetailsSurface.tsx";
import { GitSurface } from "~/components/plugins/code/GitSurface.tsx";
import { ProjectsSurface } from "~/components/plugins/code/ProjectsSurface.tsx";
import { ProjectScriptsSurface } from "~/components/plugins/code/ProjectScriptsSurface.tsx";
import { CheckpointsSurface } from "~/components/plugins/agents/CheckpointsSurface.tsx";
import { WorktreesSurface } from "~/components/plugins/code/WorktreesSurface.tsx";
import { AutomationsSurface } from "~/components/plugins/agents/AutomationsSurface.tsx";
import { ConversationsSurface } from "~/components/plugins/agents/ConversationsSurface.tsx";
import { UsageSurface } from "~/components/plugins/services/UsageSurface.tsx";
import { ArtifactsSurface } from "~/components/plugins/agents/ArtifactsSurface.tsx";
import { HandoffsSurface } from "~/components/plugins/agents/HandoffsSurface.tsx";
import { SessionsSurface } from "~/components/plugins/services/SessionsSurface.tsx";
import { ControlsSurface } from "~/components/plugins/agents/ControlsSurface.tsx";
import { TextGenSurface } from "~/components/plugins/services/TextGenSurface.tsx";
import { SecretsSurface } from "~/components/plugins/services/SecretsSurface.tsx";
import { MachinesSurface } from "~/components/plugins/services/MachinesSurface.tsx";
import { McpSurface } from "~/components/plugins/services/McpSurface.tsx";
import { focusPaneTerminal } from "~/lib/client/handoff.ts";
import { useRouteWorkspace } from "../bridge/view.ts";
import {
  activateSurface,
  closeSurface,
  moveSurface,
  openSurface,
  RIGHT_PANEL_NARROW_QUERY,
  setPanelOpen,
  useRightPanelState,
  type RightPanelScopeState,
  type RightPanelSurface,
} from "./rightPanelStore.ts";

/* T3 RightPanelTabs tab-strip scrolling (issue #417 Windows leg): the
   active tab can sit outside the scrolled strip with no affordance, so
   track overflow edges, scroll the active tab into view, and show
   chevron buttons while the strip overflows. */
const TAB_SCROLL_EDGE_TOLERANCE = 1;

function tabScrollViewport(root: HTMLElement | null): HTMLElement | null {
  return (
    root?.querySelector<HTMLElement>('[data-slot="scroll-area-viewport"]') ??
    null
  );
}

const WIDTH_STORAGE_KEY = "herdr-t3:right-panel-width";
const DEFAULT_WIDTH = 540;
const MIN_WIDTH = 360;
/** Below this the workspace canvas loses too much room (T3 parity). */
const MAX_WIDTH_FRACTION = 0.7;
const SIBLING_MIN_WIDTH = 360;

function readStoredWidth(): number {
  const value = getLocalStorageNumber(WIDTH_STORAGE_KEY);
  return value !== null && Number.isFinite(value)
    ? Math.max(MIN_WIDTH, value)
    : DEFAULT_WIDTH;
}

function panelMaxWidth(rowWidth: number | null): number {
  const fractionCap = Math.floor(window.innerWidth * MAX_WIDTH_FRACTION);
  const rowCap =
    rowWidth === null ? Infinity : Math.floor(rowWidth) - SIBLING_MIN_WIDTH;
  return Math.max(MIN_WIDTH, Math.min(fractionCap, rowCap));
}

const SURFACE_ICONS: Record<RightPanelSurface["kind"], typeof FolderGit2Icon> = {
  git: FolderGit2Icon,
  "agent-details": InfoIcon,
  projects: FolderKanbanIcon,
  scripts: SquarePlayIcon,
  checkpoints: HistoryIcon,
  worktrees: GitBranchIcon,
  automations: CalendarClockIcon,
  conversations: MessagesSquareIcon,
  usage: GaugeIcon,
  artifacts: PackageIcon,
  handoffs: ArrowLeftRightIcon,
  sessions: LayersIcon,
  controls: BotIcon,
  textgen: SparklesIcon,
  secrets: KeyRoundIcon,
  machines: ServerIcon,
  mcp: PlugIcon,
};

const SURFACE_TITLES: Record<RightPanelSurface["kind"], string> = {
  git: "Source Control",
  "agent-details": "Agent details",
  projects: "Projects",
  scripts: "Project Scripts",
  checkpoints: "Checkpoints",
  worktrees: "Worktrees",
  automations: "Automations",
  conversations: "Conversations",
  usage: "Usage",
  artifacts: "Artifacts",
  handoffs: "Handoffs",
  sessions: "Sessions",
  controls: "Controls",
  textgen: "Text Generation",
  secrets: "Secrets",
  machines: "Machines",
  mcp: "MCP",
};

function surfaceTitle(
  surface: RightPanelSurface,
  pane: PaneInfo | null,
): string {
  const title = SURFACE_TITLES[surface.kind];
  if (surface.kind === "git" || surface.kind === "agent-details") {
    return `${title} · ${pane ? paneTitle(pane) : surface.paneId}`;
  }
  return title;
}

function SurfaceContent({
  surface,
  machine,
  snapshotPanes,
  snapshotAgents,
  workspace,
}: {
  surface: RightPanelSurface;
  machine: string;
  snapshotPanes: PaneInfo[];
  snapshotAgents: AgentInfo[];
  workspace: WorkspaceInfo | null;
}) {
  const findPane = (paneId: string | null): PaneInfo | null =>
    paneId === null
      ? null
      : (snapshotPanes.find((p) => p.pane_id === paneId) ?? null);
  switch (surface.kind) {
    case "git":
      return <GitSurface machine={machine} pane={findPane(surface.paneId)} />;
    case "agent-details":
      return (
        <AgentDetailsSurface
          machine={machine}
          pane={findPane(surface.paneId)}
          agent={
            snapshotAgents.find((a) => a.pane_id === surface.paneId) ?? null
          }
        />
      );
    case "projects":
      return <ProjectsSurface machine={machine} />;
    case "scripts":
      return <ProjectScriptsSurface machine={machine} />;
    case "checkpoints":
      return (
        <CheckpointsSurface
          machine={machine}
          pane={findPane(surface.paneId)}
        />
      );
    case "worktrees":
      return <WorktreesSurface machine={machine} workspace={workspace} />;
    case "automations":
      return <AutomationsSurface machine={machine} />;
    case "conversations":
      return <ConversationsSurface machine={machine} />;
    case "usage":
      return <UsageSurface machine={machine} />;
    case "artifacts":
      return <ArtifactsSurface machine={machine} />;
    case "handoffs":
      return <HandoffsSurface machine={machine} />;
    case "sessions":
      return <SessionsSurface machine={machine} />;
    case "controls":
      return <ControlsSurface machine={machine} />;
    case "textgen":
      return <TextGenSurface machine={machine} />;
    case "secrets":
      return <SecretsSurface machine={machine} />;
    case "machines":
      return <MachinesSurface machine={machine} />;
    case "mcp":
      return <McpSurface machine={machine} />;
  }
}

interface AddAction {
  label: string;
  icon: typeof FolderGit2Icon;
  disabled?: boolean;
  run: () => void;
}

function PanelFrame({
  scope,
  state,
  machine,
  workspace,
  snapshotPanes,
  snapshotAgents,
  addActions,
  ownsDesktopTitleBar,
  onHide,
  isVisible,
  narrow = false,
}: {
  scope: string;
  state: RightPanelScopeState;
  machine: string;
  workspace: WorkspaceInfo | null;
  snapshotPanes: PaneInfo[];
  snapshotAgents: AgentInfo[];
  addActions: AddAction[];
  /** T3 `ownsDesktopTitleBar`: inline panel on Electron doubles as the
      frameless titlebar drag region (RightPanelTabs.tsx @ 9cc4018c). */
  ownsDesktopTitleBar: boolean;
  onHide: () => void;
  /** False while the narrow-layout Sheet is closed but kept mounted —
   * the tab strip must re-measure and re-reveal the active tab when the
   * sheet opens, or it can show a stale scroll position with the active
   * surface scrolled out of view (issue #480). */
  isVisible: boolean;
  /** Sheet layout: a slim title row keeps the active surface
   * identifiable while the tab strip scrolls horizontally (issue
   * #480). */
  narrow?: boolean;
}) {
  const [dragId, setDragId] = useState<string | null>(null);
  const [dropIndex, setDropIndex] = useState<number | null>(null);
  const surfaces = state.surfaces;
  const activeIndex = surfaces.findIndex((s) => s.id === state.activeSurfaceId);
  const tabListRef = useRef<HTMLDivElement>(null);
  const [tabScrollState, setTabScrollState] = useState({
    hasOverflow: false,
    canScrollLeft: false,
    canScrollRight: false,
  });

  const updateTabScrollState = useCallback((viewport: HTMLElement) => {
    const hasOverflow =
      viewport.scrollWidth - viewport.clientWidth > TAB_SCROLL_EDGE_TOLERANCE;
    const canScrollLeft =
      hasOverflow && viewport.scrollLeft > TAB_SCROLL_EDGE_TOLERANCE;
    const canScrollRight =
      hasOverflow &&
      viewport.scrollLeft + viewport.clientWidth <
        viewport.scrollWidth - TAB_SCROLL_EDGE_TOLERANCE;
    setTabScrollState((current) =>
      current.hasOverflow === hasOverflow &&
      current.canScrollLeft === canScrollLeft &&
      current.canScrollRight === canScrollRight
        ? current
        : { hasOverflow, canScrollLeft, canScrollRight },
    );
  }, []);

  const scrollTabs = (direction: -1 | 1) => {
    const viewport = tabScrollViewport(tabListRef.current);
    if (!viewport) return;
    const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    viewport.scrollBy({
      left: direction * Math.max(120, viewport.clientWidth * 0.75),
      behavior: reduceMotion ? "auto" : "smooth",
    });
  };

  // T3 attachTabList: observe scroll + resize, translate vertical wheel
  // into horizontal strip scroll.
  const attachTabList = (root: HTMLDivElement | null) => {
    tabListRef.current = root;
    const viewport = tabScrollViewport(root);
    if (!viewport) return;

    const update = () => updateTabScrollState(viewport);
    const handleWheel = (event: WheelEvent) => {
      if (event.ctrlKey || Math.abs(event.deltaX) >= Math.abs(event.deltaY))
        return;
      let delta = event.deltaY;
      if (event.deltaMode === WheelEvent.DOM_DELTA_LINE) delta *= 16;
      if (event.deltaMode === WheelEvent.DOM_DELTA_PAGE)
        delta *= viewport.clientWidth;
      const previousScrollLeft = viewport.scrollLeft;
      viewport.scrollLeft += delta;
      if (viewport.scrollLeft === previousScrollLeft) return;
      event.preventDefault();
      update();
    };

    const content = viewport.firstElementChild;
    const stopObserving = observeResize(
      content ? [viewport, content as HTMLElement] : viewport,
      update,
    );
    viewport.addEventListener("scroll", update, { passive: true });
    viewport.addEventListener("wheel", handleWheel, { passive: false });
    update();

    return () => {
      tabListRef.current = null;
      stopObserving();
      viewport.removeEventListener("scroll", update);
      viewport.removeEventListener("wheel", handleWheel);
    };
  };

  // A newly active tab, or tabs that start overflowing, can sit outside
  // the scrolled strip — keep the active tab visible (T3 parity).
  useEffect(() => {
    if (!state.activeSurfaceId || !tabScrollState.hasOverflow) return;
    const activeTab = tabListRef.current?.querySelector<HTMLElement>(
      "[data-active-tab='true']",
    );
    activeTab?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [state.activeSurfaceId, tabScrollState.hasOverflow]);

  // The narrow Sheet keeps this frame mounted while closed, so the
  // measurements above ran against a hidden (zero-size) strip. When the
  // sheet opens, re-measure and scroll the active tab back into view —
  // otherwise the strip can lead with an unrelated tab while the body
  // shows the active surface (issue #480).
  useEffect(() => {
    if (!isVisible) return;
    const viewport = tabScrollViewport(tabListRef.current);
    if (!viewport) return;
    updateTabScrollState(viewport);
    viewport
      .querySelector<HTMLElement>("[data-active-tab='true']")
      ?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [isVisible, state.activeSurfaceId, state.surfaces.length, updateTabScrollState]);

  const dropInsertFor = (targetIndex: number, e: DragEvent): number => {
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    return e.clientX < rect.left + rect.width / 2 ? targetIndex : targetIndex + 1;
  };

  const finishDrag = () => {
    setDragId(null);
    setDropIndex(null);
  };

  const activeSurface =
    surfaces.find((s) => s.id === state.activeSurfaceId) ?? null;
  const activePane =
    activeSurface?.kind === "git" || activeSurface?.kind === "agent-details"
      ? (snapshotPanes.find((p) => p.pane_id === activeSurface.paneId) ?? null)
      : null;
  const ActiveIcon = activeSurface ? SURFACE_ICONS[activeSurface.kind] : null;
  const activeTitle = activeSurface ? surfaceTitle(activeSurface, activePane) : "";

  return (
    <>
      {narrow && activeSurface !== null ? (
        <div className="flex h-(--workspace-topbar-height) min-h-(--workspace-topbar-height) shrink-0 items-center gap-1.5 border-b border-border/60 px-2">
          {ActiveIcon !== null ? (
            <ActiveIcon className="size-3.5 shrink-0 text-muted-foreground" />
          ) : null}
          <span className="min-w-0 flex-1 truncate text-sm font-medium">
            {activeTitle}
          </span>
        </div>
      ) : null}
      {/* Tab bar — T3's RightPanelTabs header strip at topbar height.
          Inline-on-Electron owns the desktop titlebar: drag-region +
          native-controls inset, interactive children stay no-drag. */}
      <div
        className={cn(
          "flex h-(--workspace-topbar-height) min-h-(--workspace-topbar-height) shrink-0 items-center gap-1 border-b border-border/60 pl-2 pr-1.5",
          ownsDesktopTitleBar && "drag-region",
          ownsDesktopTitleBar && "wco:pr-(--workspace-native-controls-inset)",
        )}
        data-right-panel-tabbar
      >
        {/* T3 RightPanelTabs: ScrollArea + scrollFade gives the overflow
            edge fade; chevrons appear while the strip overflows. */}
        <ScrollArea
          ref={attachTabList}
          hideScrollbars
          scrollFade
          className={cn(
            "min-w-0 flex-1",
            ownsDesktopTitleBar &&
              tabScrollState.hasOverflow &&
              "[-webkit-app-region:no-drag]",
          )}
        >
          <div className="flex h-full w-max min-w-full items-center gap-1">
          {surfaces.map((surface, index) => {
            const Icon = SURFACE_ICONS[surface.kind];
            const active = surface.id === state.activeSurfaceId;
            const pane =
              surface.kind === "git" || surface.kind === "agent-details"
                ? (snapshotPanes.find((p) => p.pane_id === surface.paneId) ?? null)
                : null;
            const title = surfaceTitle(surface, pane);
            const insertBefore =
              dropIndex !== null && index === dropIndex ? "before" : null;
            const insertAfter =
              dropIndex !== null && index + 1 === dropIndex ? "after" : null;
            return (
              <div
                key={surface.id}
                draggable={dragId === null || dragId === surface.id}
                onDragStart={(e) => {
                  setDragId(surface.id);
                  e.dataTransfer.setData("text/plain", surface.id);
                  e.dataTransfer.effectAllowed = "move";
                }}
                onDragOver={(e) => {
                  if (!dragId || dragId === surface.id) return;
                  e.preventDefault();
                  e.dataTransfer.dropEffect = "move";
                  setDropIndex(dropInsertFor(index, e));
                }}
                onDrop={(e) => {
                  e.preventDefault();
                  const drag = dragId ?? e.dataTransfer.getData("text/plain");
                  const insert = dropIndex;
                  finishDrag();
                  if (!drag || drag === surface.id || insert === null) return;
                  const from = surfaces.findIndex((s) => s.id === drag);
                  if (from < 0) return;
                  // hoxay moveSurface takes the post-removal index.
                  const adjusted = insert > from ? insert - 1 : insert;
                  moveSurface(scope, drag, adjusted);
                }}
                onDragEnd={finishDrag}
                className={cn(
                  // T3 RightPanelTab: h-6 text-xs chip, icon+label with a
                  // hover close affordance.
                  "group relative flex h-6 min-w-0 shrink-0 items-center gap-0.5 rounded-md pr-1.5 pl-1 text-xs",
                  ownsDesktopTitleBar && "[-webkit-app-region:no-drag]",
                  active
                    ? "bg-accent text-foreground inset-ring-1 inset-ring-border"
                    : "text-muted-foreground hover:bg-accent/60 hover:text-foreground",
                  dragId === surface.id && "opacity-50",
                )}
                data-active-tab={active || undefined}
              >
                {/* oxlint-disable-next-line herdr-t3/no-raw-control -- composite tab row (icon + label + close), same pattern as the workspace tab strip */}
                <button
                  type="button"
                  data-panel-tab={surface.id}
                  onClick={() => activateSurface(scope, surface.id)}
                  onMouseDown={(e) => e.preventDefault()}
                  className="flex min-w-0 items-center gap-1.5 rounded-md px-1.5 py-0.5 outline-none"
                >
                  <Icon className="size-3.5 shrink-0" />
                  <span className="min-w-0 max-w-36 truncate">{title}</span>
                </button>
                <span
                  className={cn(
                    "mr-1 transition-opacity",
                    active
                      ? "opacity-100"
                      : "opacity-0 group-hover:opacity-100 focus-within:opacity-100",
                  )}
                >
                  <Button
                    size="icon-xs"
                    variant="ghost"
                    aria-label={`Close ${title}`}
                    onClick={() => closeSurface(scope, surface.id)}
                  >
                    <XIcon className="size-3" />
                  </Button>
                </span>
                {insertBefore || insertAfter ? (
                  <span
                    className={cn(
                      "absolute top-0 h-full w-0.5 rounded-full bg-primary",
                      insertBefore ? "-left-0.5" : "-right-0.5",
                    )}
                  />
                ) : null}
              </div>
            );
          })}
          </div>
        </ScrollArea>
        {tabScrollState.hasOverflow ? (
          <div
            className="flex shrink-0 items-center gap-0.5 [-webkit-app-region:no-drag]"
            role="group"
            aria-label="Scroll panel tabs"
          >
            <Tooltip>
              <TooltipTrigger
                render={
                  <span className="inline-flex">
                    <Button
                      aria-label="Scroll tabs left"
                      disabled={!tabScrollState.canScrollLeft}
                      onClick={() => scrollTabs(-1)}
                      size="icon-xs"
                      variant="ghost"
                    >
                      <ChevronLeftIcon />
                    </Button>
                  </span>
                }
              />
              <TooltipPopup>Scroll tabs left</TooltipPopup>
            </Tooltip>
            <Tooltip>
              <TooltipTrigger
                render={
                  <span className="inline-flex">
                    <Button
                      aria-label="Scroll tabs right"
                      disabled={!tabScrollState.canScrollRight}
                      onClick={() => scrollTabs(1)}
                      size="icon-xs"
                      variant="ghost"
                    >
                      <ChevronRightIcon />
                    </Button>
                  </span>
                }
              />
              <TooltipPopup>Scroll tabs right</TooltipPopup>
            </Tooltip>
          </div>
        ) : null}
        <Menu>
          <MenuTrigger
            render={
              <Button
                size="icon-xs"
                variant="ghost"
                aria-label="Add panel surface"
                className="shrink-0"
              />
            }
          >
            <PlusIcon className="size-3.5" />
          </MenuTrigger>
          <MenuPopup align="start" side="bottom" sideOffset={6}>
            {addActions.map((action) => {
              const Icon = action.icon;
              return (
                <MenuItem key={action.label} disabled={action.disabled} onClick={action.run}>
                  <Icon />
                  {action.label}
                </MenuItem>
              );
            })}
          </MenuPopup>
        </Menu>
        <Tooltip>
          <TooltipTrigger
            render={
              <Button
                size="icon-xs"
                variant="ghost"
                aria-label="Hide panel"
                className="shrink-0"
                onClick={onHide}
              />
            }
          >
            <PanelLeftCloseIcon className="size-3.5" />
          </TooltipTrigger>
          <TooltipPopup side="bottom">Hide panel</TooltipPopup>
        </Tooltip>
        {/* T3 RightPanelTabs: the fixed strip reserves the top-right
            corner for native window controls when the panel owns the
            desktop titlebar. The `w-24` in-flow spacer only applies
            without layout controls — this bar always carries the add /
            hide controls, matching T3's `layoutControls` branch. */}
        {ownsDesktopTitleBar ? (
          <span
            aria-hidden
            className="pointer-events-none fixed top-(--workspace-controls-top) right-(--workspace-controls-right) h-(--workspace-topbar-height) w-28 [-webkit-app-region:no-drag]"
          />
        ) : null}
      </div>

      {/* Surface host — every open surface stays mounted (hidden when
          inactive) so scroll/selection state survives tab switches.
          No active surface falls back to T3's "Open a surface" launcher
          (RightPanelTabs RightPanelEmptyState). */}
      <div className="flex min-h-0 flex-1 flex-col">
        {surfaces.length === 0 || activeIndex < 0 ? (
          <PanelEmptyState actions={addActions} />
        ) : (
          surfaces.map((surface, index) => (
            <div
              key={surface.id}
              className={cn(
                "min-h-0 flex-1 flex-col",
                index === activeIndex ? "flex" : "hidden",
              )}
            >
              <SurfaceContent
                surface={surface}
                machine={machine}
                snapshotPanes={snapshotPanes}
                snapshotAgents={snapshotAgents}
                workspace={workspace}
              />
            </div>
          ))
        )}
      </div>
    </>
  );
}

/**
 * T3 `RightPanelEmptyState` (RightPanelTabs.tsx @ 9cc4018c): centered
 * "Open a surface" launcher listing the same actions as the "+" menu.
 * T3 adds single-key shortcuts and arrow-key highlight; hoxay has no
 * surface-shortcut layer yet, so rows are plain buttons (deferred).
 */
function PanelEmptyState({ actions }: { actions: AddAction[] }) {
  return (
    <div className="flex min-h-0 flex-1 items-center justify-center overflow-y-auto px-6 pb-(--workspace-topbar-height)">
      <div className="w-full max-w-xs py-6">
        <h3 className="mb-3 text-center text-sm font-medium text-foreground">
          Open a surface
        </h3>
        <div className="flex flex-col gap-0.5">
          {actions.map((action) => {
            const Icon = action.icon;
            return (
              // oxlint-disable-next-line herdr-t3/no-raw-control -- T3 RightPanelEmptyState launcher row (icon + label), same pattern as the tab strip
              <button
                key={action.label}
                type="button"
                disabled={action.disabled}
                onClick={action.run}
                className="flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-(--control-radius) px-2.5 text-left text-sm text-foreground transition-colors hover:bg-accent/60 disabled:cursor-not-allowed disabled:opacity-50"
              >
                <Icon className="size-4 shrink-0 text-muted-foreground" />
                <span className="min-w-0 truncate">{action.label}</span>
              </button>
            );
          })}
        </div>
      </div>
    </div>
  );
}

function useRowWidth(): [
  (host: HTMLElement | null) => void,
  number | null,
] {
  const [rowWidth, setRowWidth] = useState<number | null>(null);
  const stopRef = useRef<(() => void) | null>(null);
  const observe = useCallback((host: HTMLElement | null) => {
    stopRef.current?.();
    stopRef.current = null;
    const row = host?.parentElement ?? null;
    if (!row) return;
    const measure = () => setRowWidth(row.clientWidth);
    measure();
    stopRef.current = observeResize(row, measure);
  }, []);
  useEffect(() => () => stopRef.current?.(), []);
  return [observe, rowWidth];
}

export function RightPanel() {
  const { machine, view, snapshot } = useRouteWorkspace();
  const workspace = view.workspace ?? null;
  const scope = workspace ? `${machine}\n${workspace.workspace_id}` : "";
  const state = useRightPanelState(scope);
  const narrow = useMediaQuery(RIGHT_PANEL_NARROW_QUERY);
  // T3 `ownsDesktopTitleBar`: only the inline (wide) panel on Electron
  // doubles as the frameless titlebar drag region; the sheet never does.
  const ownsDesktopTitleBar = isElectron && !narrow;
  const [observeRow, rowWidth] = useRowWidth();
  const [width, setWidth] = useState(readStoredWidth);
  const [maxWidth, setMaxWidth] = useState(() => panelMaxWidth(null));
  const dragRef = useRef<{
    startX: number;
    startWidth: number;
    latest: number;
  } | null>(null);

  // Keep the cap in sync with the row the panel shares with the canvas.
  useEffect(() => {
    const measure = () => setMaxWidth(panelMaxWidth(rowWidth));
    measure();
    window.addEventListener("resize", measure);
    return () => window.removeEventListener("resize", measure);
  }, [rowWidth]);

  const clampedWidth = Math.min(Math.max(width, MIN_WIDTH), maxWidth);

  const onHandlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    dragRef.current = {
      startX: e.clientX,
      startWidth: clampedWidth,
      latest: clampedWidth,
    };
  };
  const onHandlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (!drag) return;
    // Panel sits on the right: dragging left grows it.
    const next = Math.min(
      Math.max(drag.startWidth + (drag.startX - e.clientX), MIN_WIDTH),
      maxWidth,
    );
    drag.latest = next;
    setWidth(next);
  };
  const onHandlePointerUp = () => {
    const drag = dragRef.current;
    if (!drag) return;
    dragRef.current = null;
    setLocalStorageNumber(WIDTH_STORAGE_KEY, drag.latest);
  };
  const onHandleKeyDown = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    const step = e.shiftKey ? 48 : 16;
    const next =
      e.key === "ArrowLeft"
        ? Math.min(width + step, maxWidth)
        : e.key === "ArrowRight"
          ? Math.max(width - step, MIN_WIDTH)
          : null;
    if (next === null) return;
    e.preventDefault();
    setWidth(next);
    setLocalStorageNumber(WIDTH_STORAGE_KEY, next);
  };

  // T3 keeps the panel mounted while `open` even with zero surfaces —
  // closing the last tab reveals the "Open a surface" launcher instead
  // of unmounting the panel.
  if (!workspace || !state.isOpen) return null;

  const focusedPane =
    snapshot?.panes.find((p) => p.pane_id === view.layout?.focused_pane_id) ??
    view.focusedPane ??
    null;
  const snapshotPanes = snapshot?.panes ?? [];
  const snapshotAgents = snapshot?.agents ?? [];

  // Git is pane-scoped: the tab targets the focused pane's repo. Check-
  // points captures the focused pane id too (its create form defaults to
  // "Focused pane"); openSurface refreshes the payload on re-open.
  const gitSurface: RightPanelSurface | null = focusedPane
    ? { id: `git:${focusedPane.pane_id}`, kind: "git", paneId: focusedPane.pane_id }
    : null;
  // Agent details is pane-scoped the same way (issue #922): one tab per
  // pane, title suffix carries the pane label.
  const agentDetailsSurface: RightPanelSurface | null = focusedPane
    ? {
        id: `agent-details:${focusedPane.pane_id}`,
        kind: "agent-details",
        paneId: focusedPane.pane_id,
      }
    : null;
  const checkpointsSurface: RightPanelSurface = {
    id: "checkpoints",
    kind: "checkpoints",
    paneId: focusedPane?.pane_id ?? null,
  };
  const allActions: AddAction[] = [
    {
      label: "Source Control",
      icon: FolderGit2Icon,
      disabled: gitSurface === null,
      run: () => gitSurface && openSurface(scope, gitSurface),
    },
    {
      label: "Agent details",
      icon: InfoIcon,
      disabled: agentDetailsSurface === null,
      run: () =>
        agentDetailsSurface && openSurface(scope, agentDetailsSurface),
    },
    {
      label: "Projects",
      icon: FolderKanbanIcon,
      run: () => openSurface(scope, { id: "projects", kind: "projects" }),
    },
    {
      label: "Project Scripts",
      icon: SquarePlayIcon,
      run: () => openSurface(scope, { id: "scripts", kind: "scripts" }),
    },
    {
      label: "Checkpoints",
      icon: HistoryIcon,
      run: () => openSurface(scope, checkpointsSurface),
    },
    {
      label: "Worktrees",
      icon: GitBranchIcon,
      run: () => openSurface(scope, { id: "worktrees", kind: "worktrees" }),
    },
    {
      label: "Automations",
      icon: CalendarClockIcon,
      run: () => openSurface(scope, { id: "automations", kind: "automations" }),
    },
    {
      label: "Conversations",
      icon: MessagesSquareIcon,
      run: () => openSurface(scope, { id: "conversations", kind: "conversations" }),
    },
    {
      label: "Usage",
      icon: GaugeIcon,
      run: () => openSurface(scope, { id: "usage", kind: "usage" }),
    },
    {
      label: "Artifacts",
      icon: PackageIcon,
      run: () => openSurface(scope, { id: "artifacts", kind: "artifacts" }),
    },
    {
      label: "Handoffs",
      icon: ArrowLeftRightIcon,
      run: () => openSurface(scope, { id: "handoffs", kind: "handoffs" }),
    },
    {
      label: "Sessions",
      icon: LayersIcon,
      run: () => openSurface(scope, { id: "sessions", kind: "sessions" }),
    },
    {
      label: "Controls",
      icon: BotIcon,
      run: () => openSurface(scope, { id: "controls", kind: "controls" }),
    },
    {
      label: "Text Generation",
      icon: SparklesIcon,
      run: () => openSurface(scope, { id: "textgen", kind: "textgen" }),
    },
    {
      label: "Secrets",
      icon: KeyRoundIcon,
      run: () => openSurface(scope, { id: "secrets", kind: "secrets" }),
    },
    {
      label: "Machines",
      icon: ServerIcon,
      run: () => openSurface(scope, { id: "machines", kind: "machines" }),
    },
    {
      label: "MCP",
      icon: PlugIcon,
      run: () => openSurface(scope, { id: "mcp", kind: "mcp" }),
    },
  ];
  const frame = (
    <PanelFrame
      scope={scope}
      state={state}
      machine={machine}
      workspace={workspace}
      snapshotPanes={snapshotPanes}
      snapshotAgents={snapshotAgents}
      addActions={allActions}
      ownsDesktopTitleBar={ownsDesktopTitleBar}
      isVisible={narrow ? state.isOpen : true}
      narrow={narrow}
      onHide={() => {
        setPanelOpen(scope, false);
        setTimeout(() => focusPaneTerminal(), 0);
      }}
    />
  );

  if (narrow) {
    return (
      <Sheet
        open={state.isOpen}
        onOpenChange={(open) => {
          if (!open) {
            setPanelOpen(scope, false);
            setTimeout(() => focusPaneTerminal(), 0);
          }
        }}
      >
        <SheetPopup
          side="right"
          showCloseButton={false}
          keepMounted
          className="w-[min(42vw,28rem)] min-w-80 max-w-[28rem] max-[760px]:w-[min(88vw,24rem)] max-[760px]:min-w-0 wco:mt-(--workspace-topbar-height) wco:h-[calc(100%-var(--workspace-topbar-height))] wco:max-h-[calc(100%-var(--workspace-topbar-height))]"
        >
          <SheetHeader className="sr-only">
            <SheetTitle>Workspace panel</SheetTitle>
          </SheetHeader>
          {frame}
        </SheetPopup>
      </Sheet>
    );
  }

  if (!state.isOpen) return null;

  return (
    <div
      ref={observeRow}
      className="relative flex h-full shrink-0 flex-col border-l border-border bg-background"
      style={{ width: clampedWidth }}
      data-right-panel=""
    >
      {/* T3 RightPanelResizeHandle: a thin drag strip on the panel's
          left edge with keyboard support via role=separator; coarse
          pointers get a wider grab area (`any-pointer-coarse` upstream,
          `pointer-coarse` here). */}
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="Resize panel"
        aria-valuenow={Math.round(clampedWidth)}
        aria-valuemin={MIN_WIDTH}
        aria-valuemax={maxWidth}
        tabIndex={0}
        className="group absolute inset-y-0 left-0 z-40 w-1 cursor-col-resize touch-none select-none pointer-coarse:-left-2 pointer-coarse:w-4"
        onPointerDown={onHandlePointerDown}
        onPointerMove={onHandlePointerMove}
        onPointerUp={onHandlePointerUp}
        onPointerCancel={onHandlePointerUp}
        onKeyDown={onHandleKeyDown}
      >
        <span
          aria-hidden
          className="pointer-events-none absolute inset-y-0 left-0 w-px -translate-x-1/2 bg-transparent transition-colors duration-150 group-hover:bg-border group-focus-visible:bg-primary/60 group-active:bg-primary/60 pointer-coarse:left-2"
        />
      </div>
      {frame}
    </div>
  );
}
