/*
 * Semantic UI observation bridge for the conformance harness (issue
 * #238). Read-only: exposes real app state — route, sidebar, theme,
 * per-pane terminal scroll — so harness/ui adapters can assert behavior
 * without DOM scraping product internals. No behavior lives here.
 */
import { currentRoute } from "~/shell/nav/router.ts";
import { getBridgeState } from "~/shell/bridge/connection.ts";
import { getPanelState } from "~/shell/panels/rightPanelStore.ts";
import { getAppearanceMode } from "../prefs/theme.ts";
import { LOCAL_MACHINE, rpc } from "../client/api.ts";
import { noteObserveBound } from "../client/diagProbe.ts";
import type { SessionSnapshot } from "../../../../shared/protocol.ts";

export interface UiState {
  route: string;
  selected_workspace: string | null;
  sidebar_open: boolean | null;
  appearance_mode: string;
  theme_resolved: "dark" | "light";
  /** paneKey (`${machine}\n${paneId}`) -> rows scrolled above bottom */
  terminals: Record<string, number>;
  /** snapshot-focused ids (local machine) — goto/tab/pane jump evidence */
  focused_tab_id: string | null;
  focused_pane_id: string | null;
  /** Right-panel chrome state (issue #810): open flag, active surface id,
   *  and open surface ids in tab order, scoped to the routed workspace. */
  right_panel_open: boolean;
  right_panel_active: string | null;
  right_panel_surfaces: string[];
  /** Context-menu chrome (issue #810): open flag and visible item
   *  labels. Context menus have no semantic store — the rendered ARIA
   *  menu (`role="menu"`/`menuitem`) is the observable truth. */
  context_menu_open: boolean;
  context_menu_items: string[];
  /** Dialog chrome (issue #810): open flag and title text from the
   *  shared dialog primitive's data-slot markers. */
  dialog_open: boolean;
  dialog_title: string | null;
  /** Value of the dialog's text input (RenameDialog's controlled
   *  field); null when no dialog input is rendered. */
  dialog_input: string | null;
  /** Tab strip (issue #810): tabs of the effective workspace, in strip
   *  order, with the product's display label (`label || "Tab N"`). */
  tabs: { id: string; label: string; active: boolean }[];
  /** TabStrip inline rename (issue #810): the rename <input> rendered
   *  inside a tab pill, and its current value. */
  tab_renaming: boolean;
  tab_rename_draft: string | null;
  /** Mounted terminal surfaces (issue #810): panes of the effective
   *  workspace currently rendered — the observable truth for split/
   *  close mutations. */
  pane_count: number;
  /** Pane zoom state (issue #810): the effective workspace's active-tab
   *  layout zoom flag from the snapshot. */
  pane_zoomed: boolean;
}

type ScrollProbe = () => number | null;
const scrollProbes = new Map<string, ScrollProbe>();

/**
 * Upper bound on the snapshot RPC inside observe() (issue #649). The route
 * and selection answers are captured synchronously before this await, so a
 * stalled `session.snapshot` round-trip must not hold the whole observation
 * hostage: past this bound the RPC-dependent fields (scroll offsets,
 * focused ids) come back absent while route/selection/sidebar/theme still
 * report. The probe deadline is 10s; 2.5s leaves the poll loop several
 * full observations inside it even when every RPC is slow.
 */
const SNAPSHOT_RPC_BOUND_MS = 2_500;

/** PaneTerminal registers its live engine's scroll position here. */
export function registerTerminalScrollProbe(key: string, probe: ScrollProbe): () => void {
  scrollProbes.set(key, probe);
  return () => {
    if (scrollProbes.get(key) === probe) scrollProbes.delete(key);
  };
}

function sidebarOpen(): boolean | null {
  try {
    const raw = window.localStorage.getItem("herdr-t3:sidebar-open");
    if (raw === "true") return true;
    if (raw === "false") return false;
  } catch {
    /* storage unavailable */
  }
  return null;
}

export async function observeUi(): Promise<UiState> {
  const route = currentRoute();
  const terminals: Record<string, number> = {};
  let focusedTabId: string | null = null;
  let focusedPaneId: string | null = null;
  // Scroll offsets are server-authoritative: herdr owns scrollback and
  // AttachScroll moves the pane viewport, while the local ghostty engine
  // Scroll offsets are server-authoritative: herdr owns scrollback and
  // AttachScroll moves the pane viewport, while the local ghostty engine
  // on an attach client never scrolls its own viewport. Prefer the
  // snapshot the bridge store already holds — it is the same data the UI
  // renders, and reading it avoids a herdr RPC round-trip on the
  // spawn->operable critical path (issue #416 follow-up). Fall back to a
  // live RPC, bounded so a slow snapshot cannot stall every observe()
  // behind it (issue #649).
  const held = getBridgeState();
  const heldSnapshot =
    held.snapshots[LOCAL_MACHINE] && !held.probeSnapshots[LOCAL_MACHINE]
      ? held.snapshots[LOCAL_MACHINE]
      : null;
  let snap: SessionSnapshot | null = heldSnapshot ?? null;
  if (!snap) {
    try {
      // Bounded wait (issue #649): `rpc` single-flights identical read-only
      // calls, so a slow in-flight snapshot would otherwise stall every
      // observe() behind it — the soak showed observe() hanging past the
      // 10s probe deadline while the route had already changed. Racing (not
      // cancelling) keeps the shared RPC alive for its other waiters.
      const res = (await Promise.race([
        rpc("session.snapshot", {}, LOCAL_MACHINE) as Promise<
          { snapshot?: SessionSnapshot } | SessionSnapshot
        >,
        new Promise<null>((resolve) => setTimeout(() => resolve(null), SNAPSHOT_RPC_BOUND_MS)),
      ])) as { snapshot?: SessionSnapshot } | SessionSnapshot | null;
      if (res === null) {
        // The bound tripped: RPC-dependent fields degrade, but record it —
        // a soak collecting __herdrT3Diag sees exactly when the RPC layer
        // was too slow to answer inside 2.5s (issue #649).
        noteObserveBound();
      }
      snap =
        res === null
          ? null
          : ((res as { snapshot?: SessionSnapshot }).snapshot ?? (res as SessionSnapshot));
    } catch {
      /* bridge offline */
    }
  }
  {
    focusedTabId = snap?.focused_tab_id ?? null;
    focusedPaneId = snap?.focused_pane_id ?? null;
    for (const pane of snap?.panes ?? []) {
      const offset = pane.scroll?.offset_from_bottom;
      if (typeof offset === "number") terminals[`${LOCAL_MACHINE}\n${pane.pane_id}`] = offset;
    }
  }
  for (const [key, probe] of scrollProbes) {
    if (terminals[key] === undefined) {
      const value = probe();
      if (value !== null) terminals[key] = value;
    }
  }
  // Panel scope mirrors WorkspaceHeader's panelScope: machine +
  // deriveWorkspace's effective workspace — the routed id when it
  // resolves, else focused/first (the header renders on the home route
  // too, so route.workspaceId alone is not enough; issue #810).
  const routedWs = route.name === "workspace" ? route.workspaceId : null;
  const wsList = snap?.workspaces ?? [];
  const panelWorkspaceId =
    (routedWs ? wsList.find((w) => w.workspace_id === routedWs)?.workspace_id : undefined) ??
    wsList.find((w) => w.workspace_id === snap?.focused_workspace_id)?.workspace_id ??
    wsList.find((w) => w.focused)?.workspace_id ??
    wsList[0]?.workspace_id ??
    "";
  const panelMachine = (route.name === "workspace" ? route.machine : null) ?? "local";
  const panel = getPanelState(`${panelMachine}\n${panelWorkspaceId}`);
  const menuEl = document.querySelector('[role="menu"]');
  const contextMenuItems = menuEl
    ? [...menuEl.querySelectorAll('[role="menuitem"]')]
        .map((e) => (e.textContent ?? "").replace(/\s+/g, " ").trim())
        .filter((t) => t.length > 0)
    : [];
  const dialogEl = document.querySelector('[data-slot="dialog-popup"]');
  const dialogTitleEl = dialogEl?.querySelector('[data-slot="dialog-title"]');
  const dialogTitle = dialogTitleEl?.textContent?.replace(/\s+/g, " ").trim() || null;
  const dialogInputEl = dialogEl?.querySelector<HTMLInputElement>("input");
  const dialogInput = dialogInputEl ? dialogInputEl.value : null;
  const tabs = (snap?.tabs ?? [])
    .filter((t) => t.workspace_id === panelWorkspaceId)
    .map((t) => ({
      id: t.tab_id,
      label: t.label || `Tab ${t.number}`,
      active: t.focused,
    }));
  const tabRenameInput = document.querySelector<HTMLInputElement>(
    '[data-slot="tab-item"] input',
  );
  const paneCount = document.querySelectorAll("[data-ui-terminal]").length;
  const layout =
    (snap?.layouts ?? []).find(
      (l) => l.workspace_id === panelWorkspaceId && l.tab_id === snap?.focused_tab_id,
    ) ??
    (snap?.layouts ?? []).find((l) => l.workspace_id === panelWorkspaceId);
  const paneZoomed = layout?.zoomed ?? false;
  return {
    route:
      route.name === "workspace"
        ? `#/w/${route.machine ?? ""}/${route.workspaceId ?? ""}`
        : route.name === "settings" && route.section
          ? `#/settings/${route.section}`
          : `#/${route.name}`,
    selected_workspace:
      route.name === "workspace" ? (route.workspaceId ?? null) : null,
    sidebar_open: sidebarOpen(),
    appearance_mode: getAppearanceMode(),
    theme_resolved: document.documentElement.classList.contains("dark") ? "dark" : "light",
    terminals,
    focused_tab_id: focusedTabId,
    focused_pane_id: focusedPaneId,
    right_panel_open: panel.isOpen,
    right_panel_active: panel.activeSurfaceId,
    right_panel_surfaces: panel.surfaces.map((s) => s.id),
    context_menu_open: menuEl !== null,
    context_menu_items: contextMenuItems,
    dialog_open: dialogEl !== null,
    dialog_title: dialogTitle,
    dialog_input: dialogInput,
    tabs,
    tab_renaming: tabRenameInput !== null,
    tab_rename_draft: tabRenameInput ? tabRenameInput.value : null,
    pane_count: paneCount,
    pane_zoomed: paneZoomed,
  };
}

declare global {
  interface Window {
    __herdrT3Ui?: { observe: () => UiState | Promise<UiState> };
  }
}

if (typeof window !== "undefined") {
  window.__herdrT3Ui = { observe: observeUi };
}
