/*
 * Workspace canvas — the pane grid area driven by real bridge data
 * (issue #84). Renders herdr's own pane layout (rects from the tab's
 * PaneLayoutSnapshot) with Ghostty PaneTerminal surfaces; focus and zoom
 * come from the snapshot, never local guesses. M1's fixture grid is gone.
 */
import {
  useEffect,
  useRef,
  useState,
  type DragEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { cn } from "~/lib/prefs/shared.ts";
import { isEditableTarget } from "~/lib/prefs/shortcuts.ts";
import { matchKeybind } from "~/lib/keybinds.ts";
import { PaneTerminal } from "~/components/pane/terminal.tsx";
import { PaneMessageDialog } from "~/components/dialogs/PaneMessageDialog.tsx";
import { PaneCopyDialog } from "~/components/dialogs/PaneDuplicateDialog.tsx";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "~/components/ui/overlays/context-menu.tsx";
import { paneCanvasView, type CanvasPaneView } from "~/lib/pane/canvas.ts";
import { operatorAfterFocusChange } from "~/lib/pane/operator.ts";
import {
  operatorAfterWindowActivity,
  subscribeWindowActivity,
} from "~/lib/desktop/activity.ts";
import { focusPaneTerminal } from "~/lib/client/handoff.ts";
import { jumpToLastPane } from "~/lib/pane/previousFocus.ts";
import { equalizePaneLayout, splitDragRatio } from "~/lib/model/paneLayout.ts";
import type { CanvasSplitView } from "~/lib/pane/canvas.ts";
import { pushNotice } from "../notifications/notices.ts";
import type { PaneInfo, PaneLayoutSnapshot } from "../../../../shared/protocol.ts";
import { useRouteWorkspace } from "../bridge/view.ts";
import { openSurface } from "../panels/rightPanelStore.ts";
import { resolveCanvasSession } from "./state.ts";
import {
  callRpc,
  ensureMachine,
  machineListOf,
  newWorkspace,
  useBridgeState,
} from "../bridge/connection.ts";
import { navigate, settingsHash } from "../nav/router.ts";
import { useWorkspaceBranch } from "../git/worktrees.ts";
import { WorkspaceContextCard } from "../overlays/PaneContextCard.tsx";
import {
  Columns2,
  Copy,
  EraserIcon,
  Info,
  Maximize2,
  Mouse,
  MousePointerClick,
  Plus,
  RefreshCw,
  Rows2,
  ScrollText,
  X,
} from "lucide-react";
import { Button } from "~/components/ui/actions/button.tsx";
import {
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyTitle,
} from "~/components/ui/feedback/empty.tsx";

/** Hit-strip thickness for split-boundary drags (issue #1264) —
 *  roughly one terminal cell, matching herdr's 1–2 cell hit_rect. */
const SPLIT_DRAG_HIT_PX = 9;

/*
 * Client-tracked `pane.right_click_passthrough` per `machine`/`pane`
 * (issue #1282). `pane.input.set` is one-way — socket-RPC `PaneInfo`
 * does not expose the field (upstream herdrdev/herdr#6426) — so the
 * pane context menu toggles from this map. Absent = herdr's
 * `right_click: "herdr"` default; out-of-band changes (herdr TUI,
 * another client, `pane.split`'s `right_click` param, server restart)
 * leave entries stale until toggled here again.
 */
const rightClickPassthrough = new Map<string, boolean>();

function paneRightClickPassthrough(machine: string, paneId: string): boolean {
  return rightClickPassthrough.get(`${machine}\n${paneId}`) ?? false;
}

/** Record the value last requested through `pane.input.set`. */
function setPaneRightClickPassthrough(
  machine: string,
  paneId: string,
  on: boolean,
): void {
  rightClickPassthrough.set(`${machine}\n${paneId}`, on);
}

function PaneSurface({
  machine,
  view,
  connected,
  zoomed,
  operator,
  onFocus,
  onOperator,
  onDetails,
  onCopy,
  dnd,
}: {
  machine: string;
  view: CanvasPaneView;
  connected: boolean;
  zoomed: boolean;
  /** this pane holds the writable attach (the inter-client operator role) */
  operator: boolean;
  onFocus: () => void;
  /** real input intent on this pane — grants the operator role (issue #584) */
  onOperator: () => void;
  onDetails: () => void;
  onCopy: () => void;
  /** Drag-swap wiring (issue #111); undefined disables dragging. */
  dnd?:
    | {
        dropTarget: boolean;
        onDragStart: (e: DragEvent) => void;
        onDragOver: (e: DragEvent) => void;
        onDrop: (e: DragEvent) => void;
        onDragEnd: () => void;
      }
    | undefined;
}) {
  const { pane, title, focused, frame, emphasis } = view;
  // Frame fractions are 0..1 of the layout area; zoomed panes get a
  // full-bleed frame from the model, matching the previous inline math.
  const style = frame
    ? {
        left: `${frame.x * 100}%`,
        top: `${frame.y * 100}%`,
        width: `${frame.width * 100}%`,
        height: `${frame.height * 100}%`,
      }
    : undefined;
  return (
    <ContextMenu>
      <ContextMenuTrigger className="contents">
        <div
          className={cn(
            "absolute overflow-hidden transition-colors",
            // Split boundaries read as a hairline divider, not a card frame
            // (interaction.md §1, issue #432): single-pane and zoomed layouts
            // get no border at all; focused panes get a slightly stronger
            // hairline, never a full blue frame (issue #112).
            emphasis === "none"
              ? "border-0"
              : emphasis === "focused"
                ? "border border-foreground/15 dark:border-foreground/30"
                : "border border-border/40",
            dnd?.dropTarget && "ring-2 ring-inset ring-primary",
          )}
          style={style}
          data-pane-id={pane.pane_id}
          data-focused={focused || undefined}
          draggable={dnd !== undefined}
          onDragStart={dnd?.onDragStart}
          onDragOver={dnd?.onDragOver}
          onDrop={dnd?.onDrop}
          onDragEnd={dnd?.onDragEnd}
          // oxlint-disable-next-line herdr-t3/no-native-title-tooltip -- pane identity tooltip over the terminal surface; a styled Tooltip popup would obstruct terminal hover
          title={title}
          // A click is explicit operating intent: it promotes the pane
          // into the operator role (writable attach). Dragging the pane
          // frame for a swap suppresses click, so reordering never
          // promotes (issue #584).
          onClick={onOperator}
          onMouseDown={() => {
            if (!focused) onFocus();
          }}
        >
          <PaneTerminal
            machine={machine}
            paneId={pane.pane_id}
            connected={connected}
            label={title}
            // Only real input intent grants the writable attach (resize
            // authority + input); merely viewing or scrolling history
            // keeps the pane on read-only ObserveTerminal so the GUI's
            // presence cannot pin its size (issues #571/#584).
            writable={operator}
            onOperatorIntent={onOperator}
          />
        </div>
      </ContextMenuTrigger>
      {/* Pane context menu (issue #113): the right-click path herdr's TUI
          offers, translated to GUI actions — every item is a whitelisted
          herdr RPC or the details surface. */}
      <ContextMenuContent>
        {/* Menu actions return focus to this pane's terminal afterwards
            (issue #128); the deferred focus wins over the menu's own
            focus restoration to the trigger. */}
        <ContextMenuItem
          onSelect={() => {
            onFocus();
            setTimeout(() => focusPaneTerminal(), 0);
          }}
        >
          <MousePointerClick /> Focus
        </ContextMenuItem>
        <ContextMenuItem
          onSelect={() => {
            void callRpc(machine, "pane.split", {
              direction: "right",
              target_pane_id: pane.pane_id,
              focus: true,
            });
            setTimeout(() => focusPaneTerminal(), 0);
          }}
        >
          <Columns2 /> Split right
        </ContextMenuItem>
        <ContextMenuItem
          onSelect={() => {
            void callRpc(machine, "pane.split", {
              direction: "down",
              target_pane_id: pane.pane_id,
              focus: true,
            });
            setTimeout(() => focusPaneTerminal(), 0);
          }}
        >
          <Rows2 /> Split down
        </ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem
          onSelect={() => {
            void callRpc(machine, "pane.zoom", { pane_id: pane.pane_id });
            setTimeout(() => focusPaneTerminal(), 0);
          }}
        >
          <Maximize2 /> {zoomed ? "Unzoom" : "Zoom"}
        </ContextMenuItem>
        {/* Right-click passthrough (issue #1282) — herdr's pane-menu
            toggle: `pane.input.set { right_click }` is absolute, and
            `PaneInfo` has no read-back (upstream herdrdev/herdr#6426),
            so the label tracks this client's last request via
            `rightClickPassthrough` map above. */}
        <ContextMenuItem
          onSelect={() => {
            const next = !paneRightClickPassthrough(machine, pane.pane_id);
            void callRpc(machine, "pane.input.set", {
              pane_id: pane.pane_id,
              right_click: next ? "pane" : "herdr",
            })
              .then(() => {
                setPaneRightClickPassthrough(machine, pane.pane_id, next);
                setTimeout(() => focusPaneTerminal(), 0);
              })
              .catch(() => {});
          }}
        >
          <Mouse />{" "}
          {paneRightClickPassthrough(machine, pane.pane_id)
            ? "Use Herdr right-click menu"
            : "Send right-clicks to pane"}
        </ContextMenuItem>
        <ContextMenuItem onSelect={onDetails}>
          <Info /> Details…
        </ContextMenuItem>
        {/* Structured copy (issue #429): labeled range candidates —
            transcript/scrollback — instead of drag-selecting the TUI. */}
        <ContextMenuItem onSelect={onCopy}>
          <Copy /> Copy output…
        </ContextMenuItem>
        {/* Scrollback editor (issue #1280): herdr opens $EDITOR on a
            scrollback snapshot as an overlay pane; the RPC carries the
            pane_id and the server enforces focused-pane targeting. */}
        <ContextMenuItem
          onSelect={() => {
            // The server only opens the editor for the workspace's focused
            // pane (stale_pane_target otherwise), so focus first when the
            // right-clicked pane is not already focused.
            void callRpc(machine, "pane.focus", { pane_id: pane.pane_id })
              .then(() =>
                callRpc(machine, "pane.edit_scrollback", { pane_id: pane.pane_id }),
              )
              .finally(() => setTimeout(() => focusPaneTerminal(), 0));
          }}
        >
          <ScrollText /> Edit scrollback
        </ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem
          destructive
          onSelect={() =>
            void callRpc(machine, "pane.clear", { pane_id: pane.pane_id })
          }
        >
          <EraserIcon /> Clear pane
        </ContextMenuItem>
        <ContextMenuItem
          destructive
          onSelect={() => void callRpc(machine, "pane.close", { pane_id: pane.pane_id })}
        >
          <X /> Close pane
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
}

export function WorkspaceCanvas() {
  const { machine, machineInfo, snapshot, view, probe, summary } = useRouteWorkspace();
  const bridge = useBridgeState();
  const { workspace, activeTab, tabPanes, layout, focusedPane } = view;
  // Attach attempts are gated on the client bridge only: the server queues
  // subscribes and reconnects ssh machines on demand, and machine reachability
  // is already surfaced by the sidebar status.
  const machineOnline = bridge.connection === "open";
  // Pane drag-swap state (issue #111) — declared before the early returns
  // below so hook order stays stable across renders.
  const [paneDragId, setPaneDragId] = useState<string | null>(null);
  const [paneDropId, setPaneDropId] = useState<string | null>(null);
  const [messagePane, setMessagePane] = useState<PaneInfo | null>(null);
  const [copyPane, setCopyPane] = useState<PaneInfo | null>(null);
  // Context card (issue #390): the inline card positions inside this
  // container; the popover fallback anchors to the header trigger.
  const canvasAreaRef = useRef<HTMLDivElement>(null);
  const branch = useWorkspaceBranch(machine, workspace?.workspace_id ?? "");
  const machines = machineListOf(bridge);
  // Issue #922: pane "Details…" opens the docked agent-details surface
  // (same scope key the right panel uses) instead of the dialog.
  const panelScope = `${machine}\n${workspace?.workspace_id ?? ""}`;
  const openAgentDetails = (pane: PaneInfo) =>
    openSurface(panelScope, {
      id: `agent-details:${pane.pane_id}`,
      kind: "agent-details",
      paneId: pane.pane_id,
    });
  const focusedPaneId = focusedPane?.pane_id ?? layout?.focused_pane_id ?? null;

  // Operator role vs pane focus (issue #584): `operatorPaneId` is the one
  // pane holding the writable attach — input AND PTY size authority.
  // It is granted only by real input intent (pane click, keystroke, mouse
  // press, paste, link activation via PaneTerminal's onOperatorIntent) and
  // released when herdr focus moves to a different pane, so a pane the
  // user merely looked at — or navigated past — cannot keep pinning its
  // size against the TUI or other clients. Viewing and history scrolling
  // never grant it.
  const [operatorPaneId, setOperatorPaneId] = useState<string | null>(null);
  // Window activity gate (issue #600, verifying #584): a hidden or blurred
  // GUI window must not hold the writable attach — its resize lock would
  // keep pinning pane sizes for a viewer nobody is watching, and buffered
  // input must not flush into panes while the window is inactive. Losing
  // activity releases the role (observe demotion returns resize authority
  // to layout/herdr); regaining it never restores one — real input intent
  // must re-grant (src/lib/desktop/activity.ts).
  const [windowActive, setWindowActive] = useState(true);
  useEffect(() => subscribeWindowActivity(setWindowActive), []);
  useEffect(() => {
    if (!windowActive) {
      setOperatorPaneId((op) => operatorAfterWindowActivity(op, false));
    }
  }, [windowActive]);
  const grantOperator = (paneId: string) => {
    if (!windowActive) return;
    setOperatorPaneId((cur) => (cur === paneId ? cur : paneId));
  };
  const prevFocusedPaneRef = useRef<string | null>(null);
  const focusSeededRef = useRef(false);
  useEffect(() => {
    if (!focusSeededRef.current) {
      focusSeededRef.current = true;
      prevFocusedPaneRef.current = focusedPaneId;
      return;
    }
    const prev = prevFocusedPaneRef.current;
    prevFocusedPaneRef.current = focusedPaneId;
    if (prev === focusedPaneId) return;
    // Demote: the writable attach — and its resize lock — returns to
    // layout/herdr control. Input already flushed stays flushed (the
    // bridge drains the slot queue ahead of the observe re-attach); input
    // still buffered in the pane's egress waits for the next promotion.
    setOperatorPaneId((op) => operatorAfterFocusChange(op, prev, focusedPaneId));
  }, [focusedPaneId]);
  // Switching machine/workspace/tab unmounts the old panes anyway; drop
  // the role so a stale id can never match a pane in the new scope.
  // Render-time adjustment (React's props-changed pattern) — no effect,
  // no extra commit.
  const operatorScope = `${machine}:${workspace?.workspace_id ?? ""}:${activeTab?.tab_id ?? ""}`;
  const [operatorScopeSeen, setOperatorScopeSeen] = useState(operatorScope);
  if (operatorScopeSeen !== operatorScope) {
    setOperatorScopeSeen(operatorScope);
    setOperatorPaneId(null);
  }

  // Keyboard pane navigation (issue #113): ⌘+Arrow on macOS,
  // Ctrl+Alt+Arrow elsewhere — modifier chords that never reach the pane
  // anyway. Runs in capture phase so the terminal's own key handling can't
  // consume the chord first; editable surfaces other than the terminal
  // (palette, dialogs, rename fields) keep their keys.
  useEffect(() => {
    if (!focusedPaneId) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing) return;
      const target = event.target;
      if (target instanceof HTMLElement) {
        if (target.closest(".ghostty-input") === null && isEditableTarget(target)) return;
        if (target.closest('[role="dialog"], [role="menu"], [data-command-palette]')) return;
      }
      // `pane.last` / `pane.focus_direction` / `pane.resize` resolve
      // through the canonical registry (shared/keybinds.json, #1287);
      // `arg` carries the direction for the directional pair
      // (issues #1286, #1264).
      const matched = matchKeybind(event, "canvas");
      if (matched?.action.id === "pane.last") {
        // No valid target -> the action no-ops like herdr's LastPane
        // and the key falls through instead of being swallowed.
        if (jumpToLastPane(machine)) event.preventDefault();
        return;
      }
      if (matched?.arg === undefined) return;
      if (matched.action.id === "pane.focus_direction") {
        event.preventDefault();
        // No pane_id: herdr resolves the source from its own focused pane,
        // so a chord fired before the focus-change snapshot re-renders
        // cannot aim from a stale pane (issue #1081 pane-ops flake).
        void callRpc(machine, "pane.focus_direction", { direction: matched.arg });
        return;
      }
      // `pane.resize` shares the same guards and focused-pane resolution
      // (issue #1264) — each press is one herdr `pane.resize` step
      // (default 0.05 ratio).
      if (matched.action.id === "pane.resize") {
        event.preventDefault();
        void callRpc(machine, "pane.resize", { direction: matched.arg });
        return;
      }
      // `pane.equalize` (issue #1264) — synthesizes Ghostty
      // equalize_splits: layout.export -> per-split layout.set_split_ratio.
      if (matched.action.id === "pane.equalize") {
        event.preventDefault();
        if (!focusedPaneId) return;
        void equalizePaneLayout(
          (method, params) => callRpc(machine, method, params),
          focusedPaneId,
        ).catch(() =>
          pushNotice({ kind: "error", title: "Could not equalize pane sizes" }),
        );
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [machine, focusedPaneId]);

  // Session-state contract (issue #421): loading, probe-only, stale,
  // down, disabled, error and genuinely-empty are distinct states with
  // distinct presentations — never one "no workspaces" catch-all. The
  // resolver is pure; see canvasState.ts for the upstream lifecycle
  // evidence behind each branch.
  const session = resolveCanvasSession({
    snapshot,
    // Summary snapshots (issue #585) are stripped sidebar data: the canvas
    // waits in `connecting` for the full-detail push the selection
    // upgrade triggers, same as a probe-only machine.
    probeSnapshot: probe || summary,
    machineInfo,
    bridgeConnection: bridge.connection,
    machineError: bridge.errors[machine],
    machinePending: bridge.pendingMachines[machine] === true,
  });
  const machineLabel = machineInfo?.label ?? machine;

  // Pane-frame model (issue #324): visible panes, normalized geometry,
  // focus and hairline emphasis — shared with the GPUI port via
  // state-projections; the React layer only maps it to DOM.
  // `paneCanvasView` is total over empty/degenerate inputs, so it is
  // computed before the session-state early returns below.
  const canvas = paneCanvasView(tabPanes, layout, focusedPane ?? null);
  const { zoomed, canDragPanes } = canvas;

  // Split-boundary drag (issue #1264): herdr's TUI hit-tests thin
  // divider strips and streams `layout.set_split_ratio` while the
  // pointer moves. The snapshot's `splits` carry the same boundaries —
  // `id` decodes to the set_split_ratio path, `ratio` places the
  // divider inside the split node's rect. Drag state lives in a ref;
  // the latest layout scope is mirrored so a tab/split change mid-drag
  // cancels instead of writing into the wrong tree (herdr's
  // topology-signature guard, mouse.rs `pane_split_target_is_current`).
  // Declared before the early returns below so hook order stays stable
  // across renders (issue #1438).
  const splitDragRef = useRef<{
    splitId: string;
    path: boolean[];
    tabId: string;
    scope: string;
    axis: "x" | "y";
    origin: number;
    length: number;
    grabOffset: number;
    lastSentAt: number;
  } | null>(null);
  const layoutScopeRef = useRef({ tabId: "", scope: "", splitIds: new Set<string>() });
  useEffect(() => {
    layoutScopeRef.current = {
      tabId: layout?.tab_id ?? "",
      scope: `${machine}:${workspace?.workspace_id ?? ""}:${layout?.tab_id ?? ""}`,
      splitIds: new Set(canvas.splits.map((s) => s.id)),
    };
  });
  const [splitDragActive, setSplitDragActive] = useState(false);
  const clearSplitDragStyles = () => {
    document.body.style.cursor = "";
    document.body.style.userSelect = "";
  };
  useEffect(() => {
    if (!splitDragActive) return;
    const onMove = (event: PointerEvent) => {
      const drag = splitDragRef.current;
      const area = canvasAreaRef.current;
      if (!drag || !area) return;
      const current = layoutScopeRef.current;
      if (current.scope !== drag.scope || current.tabId !== drag.tabId || !current.splitIds.has(drag.splitId)) {
        splitDragRef.current = null;
        setSplitDragActive(false);
        clearSplitDragStyles();
        return;
      }
      const rect = area.getBoundingClientRect();
      const span = drag.axis === "x" ? rect.width : rect.height;
      if (!(span > 0)) return;
      const pointer =
        ((drag.axis === "x" ? event.clientX - rect.left : event.clientY - rect.top) / span);
      const ratio = splitDragRatio(drag.origin, drag.length, pointer, drag.grabOffset);
      const now = Date.now();
      // herdr throttles split-ratio writes to ~30fps (mouse.rs 33ms).
      if (now - drag.lastSentAt < 33) return;
      drag.lastSentAt = now;
      void callRpc(machine, "layout.set_split_ratio", {
        tab_id: drag.tabId,
        path: drag.path,
        ratio,
      });
    };
    const onUp = () => {
      splitDragRef.current = null;
      setSplitDragActive(false);
      clearSplitDragStyles();
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
    return () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
    };
  }, [splitDragActive, machine]);
  const beginSplitDrag = (split: CanvasSplitView, event: ReactPointerEvent) => {
    if (event.button !== 0 || split.path === null) return;
    const area = canvasAreaRef.current;
    if (!area || !layout?.tab_id) return;
    const rect = area.getBoundingClientRect();
    const horizontal = split.direction === "right";
    if (split.direction !== "right" && split.direction !== "down") return;
    const span = horizontal ? rect.width : rect.height;
    if (!(span > 0)) return;
    const pointer =
      ((horizontal ? event.clientX - rect.left : event.clientY - rect.top) / span);
    const origin = horizontal ? split.frame.x : split.frame.y;
    const length = horizontal ? split.frame.width : split.frame.height;
    // Divider position along the axis: herdr lays the first child out at
    // round(area * ratio), so pos ≈ origin + length * ratio (layout.rs
    // split_rect). grabOffset absorbs the press offset like the TUI.
    const pos = origin + length * split.ratio;
    splitDragRef.current = {
      splitId: split.id,
      path: split.path,
      tabId: layout.tab_id,
      scope: `${machine}:${workspace?.workspace_id ?? ""}:${layout.tab_id}`,
      axis: horizontal ? "x" : "y",
      origin,
      length,
      grabOffset: pos - pointer,
      lastSentAt: 0,
    };
    setSplitDragActive(true);
    document.body.style.cursor = horizontal ? "col-resize" : "row-resize";
    document.body.style.userSelect = "none";
    event.preventDefault();
    event.stopPropagation();
  };
  // Unmount mid-drag (route change, session drop): restore page styles.
  useEffect(() => clearSplitDragStyles, []);

  if (session.kind === "bridge") {
    return (
      <div
        role="status"
        className="flex min-h-0 flex-1 items-center justify-center text-sm text-muted-foreground"
      >
        {session.connection === "connecting"
          ? "Connecting to herdr…"
          : "Bridge disconnected — retrying…"}
      </div>
    );
  }
  if (session.kind === "connecting" || session.kind === "loading") {
    return (
      <div
        role="status"
        className="flex min-h-0 flex-1 items-center justify-center text-sm text-muted-foreground"
      >
        {session.kind === "connecting"
          ? `Connecting to ${machineLabel}…`
          : "Loading session…"}
      </div>
    );
  }
  if (session.kind === "stale" || session.kind === "down") {
    const status = machineInfo?.status ?? "offline";
    return (
      <Empty size="compact" className="min-h-0">
        <EmptyHeader>
          <EmptyTitle>
            {machineLabel} is {status.replace(/_/g, " ")}
          </EmptyTitle>
          <EmptyDescription>
            {machineInfo?.detail ?? "Reconnect to view live panes."}
          </EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button
            size="sm"
            variant="outline"
            onClick={() => void ensureMachine(machine)}
          >
            <RefreshCw /> Reconnect
          </Button>
        </EmptyContent>
      </Empty>
    );
  }
  if (session.kind === "disabled") {
    return (
      <Empty size="compact" className="min-h-0">
        <EmptyHeader>
          <EmptyTitle>{machineLabel} is disabled</EmptyTitle>
          <EmptyDescription>
            Enable this machine in Settings → Connections to view its panes.
          </EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button
            size="sm"
            variant="outline"
            onClick={() => navigate(settingsHash("connections"))}
          >
            Open Connections
          </Button>
        </EmptyContent>
      </Empty>
    );
  }
  if (session.kind === "error") {
    return (
      <Empty size="compact" className="min-h-0">
        <EmptyHeader>
          <EmptyTitle>Could not reach {machineLabel}</EmptyTitle>
          <EmptyDescription>{session.message}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button
            size="sm"
            variant="outline"
            onClick={() => void ensureMachine(machine)}
          >
            <RefreshCw /> Retry
          </Button>
        </EmptyContent>
      </Empty>
    );
  }
  // session.kind === "live": a real session snapshot is held. An empty
  // workspace list is a genuine herdr state (the session survives its
  // last workspace — upstream close_workspaces keeps the server alive),
  // so it gets the restrained empty treatment with a recovery action.
  if (!workspace) {
    return (
      <Empty size="compact" className="min-h-0">
        <EmptyHeader>
          <EmptyTitle>No workspaces</EmptyTitle>
          <EmptyDescription>
            {machineLabel} has no workspaces in this herdr session.
          </EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button size="sm" onClick={() => void newWorkspace(machine)}>
            <Plus /> New workspace
          </Button>
        </EmptyContent>
      </Empty>
    );
  }
  if (!activeTab || tabPanes.length === 0) {
    // herdr never persists a pane-less tab or a tab-less workspace
    // (close_pane/close_active_tab cascade upward), so this is an
    // anomalous or mid-transition snapshot — report it plainly and let
    // the next pushed snapshot resolve it.
    return (
      <div
        role="status"
        className="flex min-h-0 flex-1 items-center justify-center text-sm text-muted-foreground"
      >
        No panes in this tab.
      </div>
    );
  }

  // Pane drag-swap (issue #111): dragging one pane onto another issues
  // herdr `pane.swap {source_pane_id, target_pane_id}`, exchanging their
  // layout positions. Disabled while zoomed (single visible pane).
  const paneDnd = (pane: PaneInfo) =>
    canDragPanes
      ? {
          dropTarget: paneDropId === pane.pane_id,
          onDragStart: (e: DragEvent) => {
            setPaneDragId(pane.pane_id);
            e.dataTransfer.setData("text/plain", pane.pane_id);
            e.dataTransfer.effectAllowed = "move";
          },
          onDragOver: (e: DragEvent) => {
            if (!paneDragId || paneDragId === pane.pane_id) return;
            e.preventDefault();
            e.dataTransfer.dropEffect = "move";
            setPaneDropId(pane.pane_id);
          },
          onDrop: (e: DragEvent) => {
            e.preventDefault();
            const dragId = paneDragId ?? e.dataTransfer.getData("text/plain");
            setPaneDragId(null);
            setPaneDropId(null);
            if (!dragId || dragId === pane.pane_id) return;
            void callRpc(machine, "pane.swap", {
              source_pane_id: dragId,
              target_pane_id: pane.pane_id,
            });
          },
          onDragEnd: () => {
            setPaneDragId(null);
            setPaneDropId(null);
          },
        }
      : undefined;

  const focusedAgent = focusedPane
    ? snapshot?.agents.find((a) => a.pane_id === focusedPane.pane_id)
    : undefined;

  return (
    <div className="relative min-h-0 min-w-0 flex-1 overflow-hidden p-2">
      <div ref={canvasAreaRef} className="relative h-full w-full">
        {canvas.panes.map((paneView) => (
          <PaneSurface
            key={paneView.pane.pane_id}
            machine={machine}
            view={paneView}
            connected={machineOnline}
            zoomed={zoomed}
            operator={operatorPaneId === paneView.pane.pane_id}
            onFocus={() =>
              void callRpc(machine, "pane.focus", { pane_id: paneView.pane.pane_id })
            }
            onOperator={() => grantOperator(paneView.pane.pane_id)}
            onDetails={() => openAgentDetails(paneView.pane)}
            onCopy={() => setCopyPane(paneView.pane)}
            dnd={paneDnd(paneView.pane)}
          />
        ))}
        {/* Split-boundary drag handles (issue #1264): invisible hit
            strips centered on each divider — herdr's TUI equivalent is
            the 1–2 cell `PaneSurfaceSplit.hit_rect`. Only boundaries
            whose id decodes to a `layout.set_split_ratio` path are
            draggable; the strip still shows the resize cursor. */}
        {canvas.splits.map((split) => {
          const draggable = split.path !== null;
          const horizontal = split.direction === "right";
          const vertical = split.direction === "down";
          if (!horizontal && !vertical) return null;
          const pos = horizontal
            ? split.frame.x + split.frame.width * split.ratio
            : split.frame.y + split.frame.height * split.ratio;
          const style = horizontal
            ? {
                left: `${pos * 100}%`,
                top: `${split.frame.y * 100}%`,
                width: `${SPLIT_DRAG_HIT_PX}px`,
                height: `${split.frame.height * 100}%`,
                transform: "translateX(-50%)",
              }
            : {
                left: `${split.frame.x * 100}%`,
                top: `${pos * 100}%`,
                width: `${split.frame.width * 100}%`,
                height: `${SPLIT_DRAG_HIT_PX}px`,
                transform: "translateY(-50%)",
              };
          return (
            <div
              key={split.id}
              className={cn(
                "absolute touch-none",
                horizontal ? "cursor-col-resize" : "cursor-row-resize",
              )}
              style={style}
              data-split-id={split.id}
              onPointerDown={draggable ? (e) => beginSplitDrag(split, e) : undefined}
            />
          );
        })}
        {focusedPane ? (
          <WorkspaceContextCard
            machine={machine}
            machineLabel={machineInfo?.label ?? machine}
            showMachine={machines.length > 1}
            pane={focusedPane}
            agent={focusedAgent}
            workspace={workspace}
            branch={branch}
            agents={snapshot?.agents ?? []}
            containerRef={canvasAreaRef}
            onPrompt={
              focusedPane.agent ? () => setMessagePane(focusedPane) : undefined
            }
            onDetails={() => openAgentDetails(focusedPane)}
          />
        ) : null}
      </div>
      <PaneMessageDialog
        pane={messagePane}
        machine={machine}
        onClose={() => setMessagePane(null)}
      />
      <PaneCopyDialog
        pane={copyPane}
        machine={machine}
        onClose={() => setCopyPane(null)}
      />
    </div>
  );
}

/* ------------------------------------------------------------------ */
/* Story fixture (issue #939, ui.panegrid)                            */
/* ------------------------------------------------------------------ */

/**
 * Prop-driven replica of the WorkspaceCanvas session branches and pane
 * grid for the story runner: the real component needs the bridge, so
 * the fixture takes the *resolved* session kind plus pane/layout data
 * and renders the same JSX the live branches produce — real
 * `paneCanvasView`, real `PaneTerminal` mounts (disconnected), same
 * Empty/status presentations. Drag-swap, pane context menus, details/
 * message/copy dialogs and the WorkspaceContextCard are application
 * scope and intentionally absent here.
 */
export interface PaneGridFixturePane {
  pane_id: string;
  agent?: string | null;
  agent_status?: string | null;
  focused?: boolean;
  label?: string | null;
  terminal_title?: string | null;
  terminal_title_stripped?: string | null;
  title?: string | null;
}

export interface PaneGridFixtureRect {
  height: number;
  width: number;
  x: number;
  y: number;
}

export interface PaneGridFixtureLayout {
  area?: PaneGridFixtureRect | null;
  focused_pane_id?: string | null;
  panes?: {
    focused?: boolean;
    pane_id: string;
    rect?: PaneGridFixtureRect | null;
  }[] | null;
  splits?: unknown[] | null;
  tab_id?: string;
  workspace_id?: string;
  zoomed?: boolean;
}

export type PaneGridFixtureSession =
  | "connecting"
  | "loading"
  | "stale"
  | "down"
  | "disabled"
  | "error"
  | "no-workspaces"
  | "no-panes"
  | "live";

export interface PaneGridFixtureProps {
  session?: PaneGridFixtureSession;
  machine?: string;
  machineLabel?: string;
  /** `machineInfo.status` — drives the stale/down title suffix. */
  status?: string;
  /** `machineInfo.detail` — stale/down description fallback source. */
  detail?: string;
  /** `session.message` — the error-state description. */
  message?: string;
  /** Live-grid content box in px (the `p-2` canvas padding is added). */
  width?: number;
  height?: number;
  panes?: PaneGridFixturePane[];
  layout?: PaneGridFixtureLayout | null;
  focusedPaneId?: string | null;
}

export function PaneGridFixture({
  session = "live",
  machine = "local",
  machineLabel,
  status,
  detail,
  message,
  width = 720,
  height = 420,
  panes = [],
  layout = null,
  focusedPaneId = null,
}: PaneGridFixtureProps) {
  const label = machineLabel ?? machine;
  const noop = () => {};

  if (session === "connecting" || session === "loading") {
    return (
      <div
        role="status"
        className="flex min-h-0 flex-1 items-center justify-center text-sm text-muted-foreground"
      >
        {session === "connecting"
          ? `Connecting to ${label}…`
          : "Loading session…"}
      </div>
    );
  }
  if (session === "stale" || session === "down") {
    const machineStatus = status ?? "offline";
    return (
      <Empty size="compact" className="min-h-0">
        <EmptyHeader>
          <EmptyTitle>
            {label} is {machineStatus.replace(/_/g, " ")}
          </EmptyTitle>
          <EmptyDescription>
            {detail ?? "Reconnect to view live panes."}
          </EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button size="sm" variant="outline" onClick={noop}>
            <RefreshCw /> Reconnect
          </Button>
        </EmptyContent>
      </Empty>
    );
  }
  if (session === "disabled") {
    return (
      <Empty size="compact" className="min-h-0">
        <EmptyHeader>
          <EmptyTitle>{label} is disabled</EmptyTitle>
          <EmptyDescription>
            Enable this machine in Settings → Connections to view its panes.
          </EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button size="sm" variant="outline" onClick={noop}>
            Open Connections
          </Button>
        </EmptyContent>
      </Empty>
    );
  }
  if (session === "error") {
    return (
      <Empty size="compact" className="min-h-0">
        <EmptyHeader>
          <EmptyTitle>Could not reach {label}</EmptyTitle>
          <EmptyDescription>{message ?? ""}</EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button size="sm" variant="outline" onClick={noop}>
            <RefreshCw /> Retry
          </Button>
        </EmptyContent>
      </Empty>
    );
  }
  if (session === "no-workspaces") {
    return (
      <Empty size="compact" className="min-h-0">
        <EmptyHeader>
          <EmptyTitle>No workspaces</EmptyTitle>
          <EmptyDescription>
            {label} has no workspaces in this herdr session.
          </EmptyDescription>
        </EmptyHeader>
        <EmptyContent>
          <Button size="sm" onClick={noop}>
            <Plus /> New workspace
          </Button>
        </EmptyContent>
      </Empty>
    );
  }
  if (session === "no-panes") {
    return (
      <div
        role="status"
        className="flex min-h-0 flex-1 items-center justify-center text-sm text-muted-foreground"
      >
        No panes in this tab.
      </div>
    );
  }

  // session === "live": prop-driven WorkspaceView for paneCanvasView.
  const tabPanes: PaneInfo[] = panes.map((p) => ({
    agent: p.agent ?? null,
    agent_status: (p.agent_status ?? "idle") as PaneInfo["agent_status"],
    focused: p.focused ?? false,
    label: p.label ?? null,
    pane_id: p.pane_id,
    revision: 0,
    tab_id: layout?.tab_id ?? "tab-1",
    terminal_id: `term-${p.pane_id}`,
    terminal_title: p.terminal_title ?? null,
    terminal_title_stripped: p.terminal_title_stripped ?? null,
    title: p.title ?? null,
    workspace_id: layout?.workspace_id ?? "ws-1",
  }));
  const snapLayout: PaneLayoutSnapshot | null = layout
    ? {
        area: layout.area ?? { x: 0, y: 0, width: 1, height: 1 },
        focused_pane_id: layout.focused_pane_id ?? "",
        panes: (layout.panes ?? []).map((p) => ({
          focused: p.focused ?? false,
          pane_id: p.pane_id,
          rect: p.rect ?? { x: 0, y: 0, width: 0, height: 0 },
        })),
        splits: [],
        tab_id: layout.tab_id ?? "tab-1",
        workspace_id: layout.workspace_id ?? "ws-1",
        zoomed: layout.zoomed ?? false,
      }
    : null;
  const focusedPane =
    (focusedPaneId
      ? tabPanes.find((p) => p.pane_id === focusedPaneId)
      : undefined) ??
    (snapLayout?.focused_pane_id
      ? tabPanes.find((p) => p.pane_id === snapLayout.focused_pane_id)
      : undefined) ??
    null;
  const canvas = paneCanvasView(tabPanes, snapLayout, focusedPane);

  return (
    <div
      className="relative overflow-hidden p-2"
      style={{ width: width + 16, height: height + 16 }}
    >
      <div className="relative h-full w-full">
        {canvas.panes.map((paneView) => {
          const style = paneView.frame
            ? {
                left: `${paneView.frame.x * 100}%`,
                top: `${paneView.frame.y * 100}%`,
                width: `${paneView.frame.width * 100}%`,
                height: `${paneView.frame.height * 100}%`,
              }
            : undefined;
          return (
            <div
              key={paneView.pane.pane_id}
              className={cn(
                "absolute overflow-hidden",
                paneView.emphasis === "none"
                  ? "border-0"
                  : paneView.emphasis === "focused"
                    ? "border border-foreground/15 dark:border-foreground/30"
                    : "border border-border/40",
              )}
              style={style}
              data-pane-id={paneView.pane.pane_id}
              data-focused={paneView.focused || undefined}
              // oxlint-disable-next-line herdr-t3/no-native-title-tooltip -- pane identity tooltip over the terminal surface; a styled Tooltip popup would obstruct terminal hover
              title={paneView.title}
            >
              <PaneTerminal
                machine={machine}
                paneId={paneView.pane.pane_id ?? ""}
                connected={false}
                label={paneView.title}
                writable={false}
              />
            </div>
          );
        })}
      </div>
    </div>
  );
}
