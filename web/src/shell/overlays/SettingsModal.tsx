/*
 * Settings surface — port of T3 Code's AppRouteModal + SettingsSidebarNav
 * structure (issue #83, ADR-0008 §3): a large modal over the app with a
 * left section nav and grouped setting rows. All sections are live (issue
 * #85): settings persist through src/lib/prefs/settings.ts or the OS/desktop
 * bridge, Connections drives the same MachineManager registry the sidebar
 * uses, and Diagnostics/About report real bridge, herdr and engine state.
 *
 * CPUI fixture split (issue #939): `SettingsModalView` is the pure render
 * over prop-driven section/store state; `SettingsModal` owns the router,
 * store subscriptions and effects; `SettingsModalFixture` mounts the view
 * with serializable props and local interactive state.
 */
import { Dialog as DialogPrimitive } from "@base-ui/react/dialog";
import {
  ArrowLeftIcon,
  BlocksIcon,
  EllipsisIcon,
  InfoIcon,
  PaletteIcon,
  PlusIcon,
  RefreshCwIcon,
  RotateCcwIcon,
  SearchIcon,
  ServerIcon,
  Settings2Icon,
  TerminalIcon,
  WrenchIcon,
  XIcon,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState, useSyncExternalStore, type CSSProperties, type ReactNode, type Ref, type RefObject } from "react";

import { cn } from "~/lib/prefs/shared.ts";
import { matchKeybind } from "~/lib/keybinds.ts";
import { useNativeTitlebarHeight } from "~/lib/desktop/controlsOverlay.ts";
import { StatusBadge, type StatusBadgeStatus } from "~/components/ui/feedback/status-badge.tsx";
import { Button } from "~/components/ui/actions/button.tsx";
import { DialogBackdrop } from "~/components/ui/overlays/dialog.tsx";
import { Input } from "~/components/ui/fields/input.tsx";
import { Switch } from "~/components/ui/actions/switch.tsx";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "~/components/ui/fields/select.tsx";
import { Kbd } from "~/components/ui/fields/kbd.tsx";
import { SidebarInput } from "~/components/ui/layout/sidebar.tsx";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/overlays/tooltip.tsx";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "~/components/ui/overlays/menu.tsx";
import {
  fetchHealth,
  getLoginItem,
  LOCAL_MACHINE,
  machineConnect,
  machineDisconnect,
  machineUpdate,
  setLoginItem,
  type LoginItemState,
} from "~/lib/client/api.ts";
import type {
  ConfigReloadResult,
  HealthResponse,
  IntegrationInfo,
  IntegrationListResult,
  IntegrationMutationResult,
  IntegrationTarget,
  MachineInfo,
} from "../../../../shared/protocol.ts";
import type { BridgeConnection } from "../bridge/connection.ts";
import {
  getAppearanceMode,
  getGhosttyThemeName,
  getTerminalBackground,
  isGhosttyActive,
  onAppearanceChange,
  setAppearanceMode,
  type AppearanceMode,
  type GhosttyBackgroundImage,
} from "~/lib/prefs/theme.ts";
import {
  GENERAL_DEFAULTS,
  NOTIFICATION_POSITIONS,
  NOTIFICATIONS_DEFAULTS,
  TERMINAL_DEFAULTS,
  getGeneralSettings,
  getNotificationsSettings,
  getTerminalSettings,
  onGeneralSettingsChange,
  onNotificationsSettingsChange,
  onTerminalSettingsChange,
  setGeneralSettings,
  setNotificationsSettings,
  setTerminalSettings,
  type GeneralSettings,
  type NotificationPosition,
  type NotificationsSettings,
  type TerminalSettings,
} from "~/lib/prefs/settings.ts";
import {
  ghosttyEngineStatus,
  onGhosttyEngineStatus,
  type GhosttyEngineStatus,
} from "~/lib/ghostty/session.ts";
import {
  formatVisibleAnimationDiagnostics,
  visibleAnimationDiagnostics,
} from "~/lib/animate/visibleAnimation.ts";
import { MachineDialog, type MachineDialogState } from "~/components/dialogs/MachineDialog.tsx";
import { ThemeModeTiles } from "~/components/ThemeModeTiles.tsx";
import {
  callRpc,
  machineListOf,
  useBridgeState,
} from "../bridge/connection.ts";
import { closeSettings, navigate, settingsHash, useRoute } from "../nav/router.ts";

const SECTIONS = [
  { id: "general", label: "General", icon: Settings2Icon },
  { id: "appearance", label: "Appearance", icon: PaletteIcon },
  { id: "connections", label: "Connections", icon: ServerIcon },
  { id: "terminal", label: "Terminal", icon: TerminalIcon },
  { id: "diagnostics", label: "Diagnostics", icon: WrenchIcon },
  { id: "integrations", label: "Integrations", icon: BlocksIcon },
  { id: "about", label: "About", icon: InfoIcon },
] as const;

export type SectionId = (typeof SECTIONS)[number]["id"];

/* Settings-search index (T3 `_chat.settings.tsx` searchableSetting targets):
 * individual rows are searchable, not just section names. `anchor` matches
 * the SettingsRow id / section element id the result scrolls to. */
const SETTING_SEARCH: { anchor: string; label: string; section: SectionId; terms: string }[] = [
  { anchor: "setting-launch-at-login", label: "Launch at login", section: "general", terms: "startup boot open at login" },
  { anchor: "setting-confirm-close", label: "Confirm before closing workspace", section: "general", terms: "close ask confirm panes" },
  { anchor: "setting-notification-position", label: "Notification position", section: "general", terms: "toast notice corner position top right bottom left center" },
  { anchor: "setting-theme-mode", label: "Appearance", section: "appearance", terms: "theme mode light dark system color scheme" },
  { anchor: "setting-ghostty-sync", label: "Ghostty theme sync", section: "appearance", terms: "ghostty terminal colors palette sync" },
  { anchor: "setting-add-machine", label: "Add machine", section: "connections", terms: "ssh remote endpoint add machine" },
  { anchor: "setting-font", label: "Font", section: "terminal", terms: "family monospace typeface" },
  { anchor: "setting-font-size", label: "Font size", section: "terminal", terms: "px size terminal" },
  { anchor: "setting-line-height", label: "Line height", section: "terminal", terms: "spacing rows height" },
  { anchor: "setting-scrollback", label: "Scrollback lines", section: "terminal", terms: "history buffer scroll" },
  { anchor: "setting-copy-on-select", label: "Copy on select", section: "terminal", terms: "selection clipboard copy automatic" },
  { anchor: "setting-bridge", label: "Bridge", section: "diagnostics", terms: "rpc connection websocket status" },
  { anchor: "setting-herdr", label: "Herdr", section: "diagnostics", terms: "version protocol socket reachable" },
  { anchor: "setting-ghostty-engine", label: "Ghostty engine", section: "diagnostics", terms: "wasm libghostty status" },
  { anchor: "setting-app-version", label: "App version", section: "diagnostics", terms: "build version commit" },
  { anchor: "setting-motion-gate", label: "Motion visibility gate", section: "diagnostics", terms: "animation spinner working motion visibility reduced report" },
  { anchor: "setting-integrations", label: "Integrations", section: "integrations", terms: "agent cli install integrations pi claude codex" },
  { anchor: "setting-config-reload", label: "Reload herdr config", section: "diagnostics", terms: "config reload server restart pick up changes" },
  { anchor: "setting-about-app", label: "hoxay", section: "about", terms: "version about" },
  { anchor: "setting-license", label: "License", section: "about", terms: "mit license notices" },
];

const POSITION_LABELS: Record<NotificationPosition, string> = {
  "top-left": "Top left",
  "top-center": "Top center",
  "top-right": "Top right",
  "bottom-left": "Bottom left",
  "bottom-center": "Bottom center",
  "bottom-right": "Bottom right",
};

function SettingsRow({
  label,
  description,
  anchor,
  children,
}: {
  label: string;
  description?: string;
  /** DOM id so settings search can scroll to this row (T3 search targets). */
  anchor?: string;
  children?: ReactNode;
}) {
  return (
    <div
      id={anchor}
      data-slot="settings-row"
      className="flex scroll-mt-4 items-center justify-between gap-4 px-3 py-3 sm:px-4"
    >
      <div className="min-w-0 flex-1 space-y-1">
        <h3 className="text-sm font-medium text-foreground">{label}</h3>
        {description ? (
          <p className="text-xs leading-normal text-muted-foreground">{description}</p>
        ) : null}
      </div>
      <div className="flex shrink-0 items-center gap-2">{children}</div>
    </div>
  );
}

function SettingsSection({
  title,
  headerAction,
  children,
}: {
  title: string;
  headerAction?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section className="flex flex-col gap-2.5">
      <div className="flex min-h-7 items-center justify-between gap-x-4 px-3 sm:px-4">
        <h2 className="flex min-h-7 items-center gap-2 text-base font-semibold text-foreground">
          {title}
        </h2>
        {headerAction ? (
          <div className="flex min-h-7 min-w-7 items-center justify-end">{headerAction}</div>
        ) : null}
      </div>
      <div
        data-slot="settings-group"
        className="relative overflow-visible rounded-xl border border-border/60 bg-card/40 shadow-xs/5 *:not-first:border-t *:not-first:border-border/50 [&>[data-slot=settings-row]]:rounded-none"
      >
        {children}
      </div>
    </section>
  );
}

/* ------------------------- shared section state ------------------------ */

/** Store slices every section view reads — the prop bundle the fixture
 *  serializes. */
export interface SettingsSectionState {
  general: GeneralSettings;
  notifications: NotificationsSettings;
  terminal: TerminalSettings;
  appearance: AppearanceMode;
  /** `isGhosttyActive()` snapshot — the Ghostty palette bridge state. */
  ghosttyActive: boolean;
  /** `getGhosttyThemeName()` snapshot (null when unnamed). */
  ghosttyThemeName: string | null;
  /** `getTerminalBackground()` snapshot — only meaningful while the
   *  Ghostty appearance sync is active. */
  terminalBackground: { opacity: number; image: GhosttyBackgroundImage | null };
  loginItem: LoginItemState | null;
  machines: MachineInfo[];
  bridgeConnection: BridgeConnection;
  health: HealthResponse | null;
  healthError: string | null;
  ghosttyEngine: GhosttyEngineStatus;
  motionDiagCopied: boolean;
  /** Agent CLI integration management state (issue #1284) — the
   *  `integration.list` payload for `machine`, plus in-flight markers. */
  integrations: IntegrationsSectionState;
  /** `server.reload_config` probe state (issue #1281). */
  configReload: ConfigReloadState;
}

/** Integration section slice — `machine` is the herdr server the list
 *  was fetched from; `list === null` means not yet loaded. */
export interface IntegrationsSectionState {
  machine: string;
  list: IntegrationInfo[] | null;
  loading: boolean;
  error: string | null;
  /** Batch "install recommended" in flight (herdr `installing_integrations`). */
  installing: boolean;
  /** Per-target install/uninstall calls in flight. */
  busyTargets: IntegrationTarget[];
  /** Result `details.messages` lines, capped like herdr's overlay. */
  messages: string[];
}

/** Last `server.reload_config` outcome for the Diagnostics row. */
export interface ConfigReloadState {
  loading: boolean;
  report: ConfigReloadResult | null;
  error: string | null;
}

/** Mutation callbacks the modal and section views fire; the container
 *  wires the real stores/router/IPC, the fixture wires local state. */
export interface SettingsSectionActions {
  onQueryChange: (query: string) => void;
  onClearSearch: () => void;
  onSectionSelect: (section: SectionId) => void;
  onOpenSetting: (entry: (typeof SETTING_SEARCH)[number]) => void;
  onLoginItemChange: (openAtLogin: boolean) => void;
  onConfirmCloseChange: (checked: boolean) => void;
  onNotificationPositionChange: (position: NotificationPosition) => void;
  onAppearanceModeChange: (mode: AppearanceMode) => void;
  onFontFamilyCommit: (value: string) => void;
  onFontSizeChange: (value: number) => void;
  onLineHeightChange: (value: number | null) => void;
  onScrollbackChange: (value: number) => void;
  onCopyOnSelectChange: (checked: boolean) => void;
  onAddMachine: () => void;
  onMachineConnect: (machine: MachineInfo, action: "connect" | "disconnect") => void;
  onMachineEnableToggle: (machine: MachineInfo) => void;
  onMachineDialog: (state: MachineDialogState) => void;
  onRefreshHealth: () => void;
  onCopyMotionDiag: () => void;
  onIntegrationMachineChange: (machineId: string) => void;
  onIntegrationRefresh: () => void;
  onIntegrationInstallAll: () => void;
  onIntegrationInstall: (target: IntegrationTarget) => void;
  onIntegrationUninstall: (target: IntegrationTarget) => void;
  /** Fire `server.reload_config` for the local herdr server. */
  onConfigReload: () => void;
}

/** `machineConnectAction` minus the `run` closure — the view renders
 *  the label, the container/fixture owns the side effect. */
export function machineConnectAction(
  machine: MachineInfo,
): { label: string; action: "connect" | "disconnect" } | null {
  if (machine.kind === "local") return null;
  if (machine.status === "online" || machine.status === "connecting" || machine.status === "reconnecting") {
    return { label: "Disconnect", action: "disconnect" };
  }
  if (!machine.enabled) return null;
  const reconnect = machine.status !== "offline";
  return { label: reconnect ? "Reconnect" : "Connect", action: "connect" };
}

function machineStatusBadge(status: MachineInfo["status"]): StatusBadgeStatus {
  return status === "online"
    ? "ok"
    : status === "offline" || status === "unreachable" || status === "error"
      ? "error"
      : "warning";
}

/* ------------------------------ section views -------------------------- */

export function GeneralSectionView({
  state,
  actions,
}: {
  state: SettingsSectionState;
  actions: SettingsSectionActions;
}) {
  const { loginItem, general, notifications } = state;
  return (
    <div className="flex flex-col gap-8">
      <SettingsSection title="Application">
        <SettingsRow
          anchor="setting-launch-at-login"
          label="Launch at login"
          description={
            loginItem === null
              ? "Available in the desktop app."
              : loginItem.supported
                ? "Start hoxay when you sign in."
                : "Not supported on this platform."
          }
        >
          <Switch
            aria-label="Launch at login"
            checked={loginItem?.openAtLogin ?? false}
            disabled={loginItem === null || !loginItem.supported}
            onCheckedChange={(checked) => actions.onLoginItemChange(checked === true)}
          />
        </SettingsRow>
        <SettingsRow
          anchor="setting-confirm-close"
          label="Confirm before closing workspace"
          description="Ask before closing a workspace that still has panes."
        >
          <Switch
            aria-label="Confirm before closing workspace"
            checked={general.confirmCloseWorkspace}
            onCheckedChange={(checked) => actions.onConfirmCloseChange(checked === true)}
          />
        </SettingsRow>
      </SettingsSection>
      <SettingsSection title="Notifications">
        <SettingsRow
          anchor="setting-notification-position"
          label="Notification position"
          description="Where in-app notices stack. Top positions stay clear of the window titlebar."
        >
          <Select
            value={notifications.position}
            onValueChange={(v) =>
              actions.onNotificationPositionChange(v as NotificationPosition)
            }
          >
            <SelectTrigger className="w-36" aria-label="Notification position">
              <SelectValue>{POSITION_LABELS[notifications.position]}</SelectValue>
            </SelectTrigger>
            <SelectContent>
              {NOTIFICATION_POSITIONS.map((p) => (
                <SelectItem key={p} value={p}>
                  {POSITION_LABELS[p]}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </SettingsRow>
      </SettingsSection>
    </div>
  );
}

export function AppearanceSectionView({
  state,
  actions,
}: {
  state: SettingsSectionState;
  actions: SettingsSectionActions;
}) {
  const { appearance, ghosttyActive, ghosttyThemeName, terminalBackground } = state;
  return (
    <div className="flex flex-col gap-8">
      {/* T3 renders the mode tiles as standalone cards under the section
          heading, not inside the grouped settings card. */}
      <section id="setting-theme-mode" className="flex scroll-mt-4 flex-col gap-2.5">
        <h2 className="flex min-h-7 items-center gap-2 px-3 text-base font-semibold text-foreground sm:px-4">
          Theme
        </h2>
        <ThemeModeTiles mode={appearance} onChange={actions.onAppearanceModeChange} />
      </section>
      <SettingsSection title="Terminal">
        <SettingsRow
          anchor="setting-ghostty-sync"
          label="Ghostty theme sync"
          description={
            appearance === "ghostty"
              ? ghosttyActive
                ? `Interface and terminal colors follow your Ghostty theme${ghosttyThemeName ? ` (${ghosttyThemeName})` : ""}.`
                : "Ghostty sync selected, but no Ghostty palette is available — the default theme is used."
              : "Interface and terminal colors follow your Ghostty configuration."
          }
        >
          <Switch
            aria-label="Ghostty theme sync"
            checked={appearance === "ghostty"}
            onCheckedChange={(checked) =>
              actions.onAppearanceModeChange(checked === true ? "ghostty" : "system")
            }
          />
        </SettingsRow>
        {(() => {
          const bg = terminalBackground;
          if (!bg.image) return null;
          const img = bg.image;
          const parts = [
            img.fit ?? "contain",
            img.position && img.position !== "center" ? img.position : null,
            img.repeat ? "repeat" : null,
            img.opacity !== undefined && img.opacity !== 1 ? `opacity ${img.opacity}` : null,
            bg.opacity !== 1 ? `background opacity ${bg.opacity}` : null,
          ].filter(Boolean);
          return (
            <SettingsRow
              anchor="setting-ghostty-background-image"
              label="Terminal background image"
              description={`${img.path}${parts.length ? ` — ${parts.join(", ")}` : ""}`}
            />
          );
        })()}
      </SettingsSection>
    </div>
  );
}

function MachineRowView({
  machine,
  onDialog,
  onConnect,
  onEnableToggle,
}: {
  machine: MachineInfo;
  onDialog: (state: MachineDialogState) => void;
  onConnect: (machine: MachineInfo, action: "connect" | "disconnect") => void;
  onEnableToggle: (machine: MachineInfo) => void;
}) {
  const action = machineConnectAction(machine);
  const ssh = machine.kind === "ssh";
  return (
    <SettingsRow
      label={machine.label}
      description={
        machine.detail ??
        (machine.kind === "local"
          ? "This machine"
          : [machine.target, machine.session].filter(Boolean).join(" · ") || "SSH endpoint")
      }
    >
      <StatusBadge status={machineStatusBadge(machine.status)} size="sm">
        {machine.status}
        {machine.version ? ` · herdr ${machine.version}` : ""}
      </StatusBadge>
      {action ? (
        <Button size="sm" variant="outline" onClick={() => onConnect(machine, action.action)}>
          {action.label}
        </Button>
      ) : null}
      {ssh ? (
        <DropdownMenu>
          <DropdownMenuTrigger
            render={<Button size="icon-sm" variant="ghost" aria-label={`Actions for ${machine.label}`} />}
          >
            <EllipsisIcon />
          </DropdownMenuTrigger>
          <DropdownMenuContent>
            <DropdownMenuItem onClick={() => onDialog({ mode: "rename", machine })}>
              Rename…
            </DropdownMenuItem>
            <DropdownMenuItem onClick={() => onEnableToggle(machine)}>
              {machine.enabled ? "Disable" : "Enable"}
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem onClick={() => onDialog({ mode: "remove", machine })}>
              Remove…
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      ) : null}
    </SettingsRow>
  );
}

export function ConnectionsSectionView({
  state,
  actions,
  machineDialog,
  onMachineDialogClose,
}: {
  state: SettingsSectionState;
  actions: SettingsSectionActions;
  machineDialog: MachineDialogState | null;
  onMachineDialogClose: () => void;
}) {
  const machines = state.machines;
  return (
    <div className="flex flex-col gap-8">
      <div id="setting-add-machine" className="scroll-mt-4">
      <SettingsSection
        title="Machines"
        headerAction={
          <Button size="xs" variant="ghost-muted" onClick={actions.onAddMachine}>
            <PlusIcon className="size-3" />
            Add machine
          </Button>
        }
      >
        <p className="px-3 pb-2 pt-3 text-xs text-muted-foreground sm:px-4">
          SSH endpoints and the local session hoxay can attach to.
        </p>
        {machines.map((m) => (
          <MachineRowView
            key={m.id}
            machine={m}
            onDialog={actions.onMachineDialog}
            onConnect={actions.onMachineConnect}
            onEnableToggle={actions.onMachineEnableToggle}
          />
        ))}
        {machines.length === 0 ? (
          <p className="px-3 pb-3 text-xs text-muted-foreground sm:px-4">
            No machines configured yet.
          </p>
        ) : null}
      </SettingsSection>
      </div>
      <MachineDialog state={machineDialog} onClose={onMachineDialogClose} />
    </div>
  );
}

export function TerminalSectionView({
  state,
  actions,
}: {
  state: SettingsSectionState;
  actions: SettingsSectionActions;
}) {
  const { terminal } = state;
  return (
    <div className="flex flex-col gap-8">
      <SettingsSection title="Terminal">
        <SettingsRow anchor="setting-font" label="Font" description="Terminal font family; empty uses the app monospace stack.">
          <Input
            key={terminal.fontFamily}
            className="w-56"
            defaultValue={terminal.fontFamily}
            placeholder="SF Mono, Menlo, monospace"
            aria-label="Terminal font family"
            onBlur={(e) => {
              const value = e.currentTarget.value.trim();
              if (value !== terminal.fontFamily) actions.onFontFamilyCommit(value);
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") e.currentTarget.blur();
            }}
          />
        </SettingsRow>
        <SettingsRow anchor="setting-font-size" label="Font size" description="Base terminal size in pixels.">
          <Input
            className="w-24"
            type="number"
            min={8}
            max={32}
            step={0.5}
            value={terminal.fontSize}
            aria-label="Terminal font size"
            onChange={(e) => {
              const value = Number(e.currentTarget.value);
              if (Number.isFinite(value)) actions.onFontSizeChange(value);
            }}
          />
        </SettingsRow>
        <SettingsRow anchor="setting-line-height" label="Line height" description="Cell height as a multiple of the font size.">
          <Select
            value={terminal.lineHeight === null ? "auto" : String(terminal.lineHeight)}
            onValueChange={(v) =>
              actions.onLineHeightChange(v === "auto" ? null : Number(v))
            }
          >
            <SelectTrigger className="w-32" aria-label="Line height">
              <SelectValue>{terminal.lineHeight === null ? "Auto" : `${terminal.lineHeight}×`}</SelectValue>
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="auto">Auto</SelectItem>
              <SelectItem value="1.15">1.15×</SelectItem>
              <SelectItem value="1.3">1.3×</SelectItem>
              <SelectItem value="1.5">1.5×</SelectItem>
            </SelectContent>
          </Select>
        </SettingsRow>
        <SettingsRow
          anchor="setting-scrollback"
          label="Scrollback lines"
          description="Lines of history kept per pane; applies to open panes immediately."
        >
          <Input
            className="w-24"
            type="number"
            min={100}
            max={100000}
            step={100}
            value={terminal.scrollbackLines}
            aria-label="Terminal scrollback lines"
            onChange={(e) => {
              const value = Number(e.currentTarget.value);
              if (Number.isFinite(value)) actions.onScrollbackChange(value);
            }}
          />
        </SettingsRow>
        <SettingsRow
          anchor="setting-copy-on-select"
          label="Copy on select"
          description="Copy a finished text selection to the clipboard automatically. Applies to open panes immediately."
        >
          <Switch
            aria-label="Copy on select"
            checked={terminal.copyOnSelect}
            onCheckedChange={(checked) =>
              actions.onCopyOnSelectChange(checked === true)
            }
          />
        </SettingsRow>
      </SettingsSection>
    </div>
  );
}

export function DiagnosticsSectionView({
  state,
  actions,
}: {
  state: SettingsSectionState;
  actions: SettingsSectionActions;
}) {
  const {
    bridgeConnection,
    health,
    healthError,
    ghosttyEngine,
    motionDiagCopied,
    configReload,
  } = state;
  return (
    <div className="flex flex-col gap-8">
      <SettingsSection
        title="Diagnostics"
        headerAction={
          <Button size="sm" variant="ghost" onClick={actions.onRefreshHealth}>
            <RefreshCwIcon className="size-3.5" />
            Refresh
          </Button>
        }
      >
        <SettingsRow anchor="setting-bridge" label="Bridge" description="herdr RPC connection state.">
          <StatusBadge
            status={
              bridgeConnection === "open" ? "ok" : bridgeConnection === "closed" ? "error" : "warning"
            }
            size="sm"
          >
            {bridgeConnection === "open"
              ? "Connected"
              : bridgeConnection === "connecting"
                ? "Connecting"
                : "Disconnected"}
          </StatusBadge>
        </SettingsRow>
        <SettingsRow
          anchor="setting-herdr"
          label="Herdr"
          description={
            health?.herdr.reachable
              ? `Reachable at ${health.herdr.socket}`
              : health
                ? `Unreachable${health.herdr.error ? ` — ${health.herdr.error}` : ""}`
                : healthError ?? "Checking…"
          }
        >
          <StatusBadge
            status={health ? (health.herdr.reachable ? "ok" : "error") : "neutral"}
            size="sm"
          >
            {health
              ? health.herdr.reachable
                ? `v${health.herdr.version ?? "?"} · protocol ${health.herdr.protocol ?? "?"}`
                : "Unreachable"
              : healthError
                ? "Error"
                : "Checking…"}
          </StatusBadge>
        </SettingsRow>
        <SettingsRow
          anchor="setting-ghostty-engine"
          label="Ghostty engine"
          description="libghostty-vt WASM terminal core."
        >
          <StatusBadge
            status={
              ghosttyEngine === "ready" ? "ok" : ghosttyEngine === "error" ? "error" : "neutral"
            }
            size="sm"
          >
            {ghosttyEngine === "idle"
              ? "Not loaded"
              : ghosttyEngine === "loading"
                ? "Loading…"
                : ghosttyEngine === "ready"
                  ? "Ready"
                  : "Error"}
          </StatusBadge>
        </SettingsRow>
        <SettingsRow anchor="setting-app-version" label="App version" description="Build identity for support.">
          <span className="font-mono text-xs text-muted-foreground">
            {health ? `${health.version} (${health.commit.slice(0, 8)})` : healthError ? "Unavailable" : "…"}
          </span>
        </SettingsRow>
        <SettingsRow
          anchor="setting-motion-gate"
          label="Motion visibility gate"
          description="Captures the inputs that gate Working/connect spinners (issue #420): reduced-motion, document visibility, observer state and computed animation values. Paste the report into the issue when animations look frozen."
        >
          <Button size="sm" variant="ghost" onClick={actions.onCopyMotionDiag}>
            {motionDiagCopied ? "Copied" : "Copy report"}
          </Button>
        </SettingsRow>
        <SettingsRow
          anchor="setting-config-reload"
          label="Reload herdr config"
          description="Re-read herdr server configuration from disk and apply it live."
        >
          <StatusBadge
            status={
              configReload.loading
                ? "neutral"
                : configReload.error || configReload.report?.status === "failed"
                  ? "error"
                  : configReload.report?.status === "partial"
                    ? "warning"
                    : configReload.report?.status === "applied"
                      ? "ok"
                      : "neutral"
            }
            size="sm"
          >
            {configReload.loading
              ? "Reloading…"
              : configReload.error
                ? "Error"
                : configReload.report
                  ? configReload.report.status
                  : "Idle"}
          </StatusBadge>
          <Button
            size="sm"
            variant="ghost"
            disabled={configReload.loading}
            onClick={actions.onConfigReload}
          >
            Reload
          </Button>
        </SettingsRow>
        {configReload.error ||
        (configReload.report && configReload.report.diagnostics.length > 0) ? (
          <div className="flex flex-col gap-1 px-3 py-2.5 sm:px-4">
            {configReload.error ? (
              <p className="text-xs text-destructive">{configReload.error}</p>
            ) : null}
            {configReload.report?.diagnostics.slice(0, 6).map((line, i) => (
              <p key={i} className="text-xs text-muted-foreground">
                {line}
              </p>
            ))}
          </div>
        ) : null}
      </SettingsSection>
    </div>
  );
}

/** herdr `integration_needs_install` (settings.rs:29): outdated, or
 *  available but not installed — the batch "install recommended" set. */
function integrationNeedsInstall(info: IntegrationInfo): boolean {
  return (
    info.state === "outdated" || (info.available && info.state === "not_installed")
  );
}

function integrationStatus(info: IntegrationInfo): {
  badge: StatusBadgeStatus;
  label: string;
} {
  switch (info.state) {
    case "current":
      return { badge: "ok", label: "Installed" };
    case "outdated":
      return { badge: "warning", label: "Update available" };
    case "not_installed":
      return info.available
        ? { badge: "info", label: "Available" }
        : { badge: "neutral", label: "Not found" };
  }
}

/** Integrations section (issue #1284) — herdr Settings ▸ Integrations:
 *  per-target install state plus a batch install of everything needing
 *  it. hoxay adds per-row install/uninstall since `integration.uninstall`
 *  has no TUI surface (CLI-only upstream). */
export function IntegrationsSectionView({
  state,
  actions,
}: {
  state: SettingsSectionState;
  actions: SettingsSectionActions;
}) {
  const { integrations, machines } = state;
  const list = integrations.list ?? [];
  const needsInstall = list.filter(integrationNeedsInstall);
  const busy = new Set(integrations.busyTargets);
  return (
    <div className="flex flex-col gap-8">
      <SettingsSection
        title="Agent integrations"
        headerAction={
          <div className="flex items-center gap-2">
            {machines.length > 1 ? (
              <Select
                value={integrations.machine}
                onValueChange={(v) => actions.onIntegrationMachineChange(v)}
              >
                <SelectTrigger
                  className="w-36"
                  aria-label="Integration host machine"
                >
                  <SelectValue>
                    {machines.find((m) => m.id === integrations.machine)?.label ??
                      integrations.machine}
                  </SelectValue>
                </SelectTrigger>
                <SelectContent>
                  {machines.map((m) => (
                    <SelectItem key={m.id} value={m.id}>
                      {m.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            ) : null}
            <Button
              size="sm"
              variant="ghost"
              onClick={actions.onIntegrationRefresh}
              disabled={integrations.loading}
            >
              <RefreshCwIcon className="size-3.5" />
              Refresh
            </Button>
            <Button
              size="sm"
              onClick={actions.onIntegrationInstallAll}
              disabled={integrations.installing || needsInstall.length === 0}
            >
              {integrations.installing ? "Installing…" : "Install recommended"}
            </Button>
          </div>
        }
      >
        {integrations.error ? (
          <div className="px-3 py-3 text-sm text-destructive sm:px-4">
            {integrations.error}
          </div>
        ) : integrations.loading && integrations.list === null ? (
          <div className="px-3 py-3 text-sm text-muted-foreground sm:px-4">
            Loading integrations…
          </div>
        ) : list.length === 0 ? (
          <div className="px-3 py-3 text-sm text-muted-foreground sm:px-4">
            No integration targets available
          </div>
        ) : (
          list.map((info) => {
            const status = integrationStatus(info);
            const isBusy = busy.has(info.target);
            const action = integrationNeedsInstall(info) ? (
              <Button
                size="sm"
                variant="secondary"
                disabled={isBusy || integrations.installing}
                onClick={() => actions.onIntegrationInstall(info.target)}
              >
                {isBusy ? "…" : info.state === "outdated" ? "Update" : "Install"}
              </Button>
            ) : info.state === "current" ? (
              <Button
                size="sm"
                variant="ghost"
                disabled={isBusy}
                onClick={() => actions.onIntegrationUninstall(info.target)}
              >
                {isBusy ? "…" : "Uninstall"}
              </Button>
            ) : null;
            return (
              <SettingsRow
                key={info.target}
                anchor={`setting-integration-${info.target}`}
                label={info.label}
                description={`${info.command} · ${info.available ? "agent CLI detected" : "agent CLI not found on this host"}`}
              >
                <StatusBadge status={status.badge} size="sm">
                  {status.label}
                </StatusBadge>
                {action}
              </SettingsRow>
            );
          })
        )}
      </SettingsSection>
      {integrations.messages.length > 0 ? (
        <SettingsSection title="Results">
          {integrations.messages.slice(0, 6).map((message, i) => (
            <div
              key={i}
              className="px-3 py-1 text-xs text-muted-foreground sm:px-4"
            >
              {message}
            </div>
          ))}
        </SettingsSection>
      ) : null}
    </div>
  );
}

export function AboutSectionView({
  state,
}: {
  state: SettingsSectionState;
}) {
  const { health } = state;
  return (
    <div className="flex flex-col gap-8">
      <SettingsSection title="About">
        <SettingsRow anchor="setting-about-app" label="hoxay" description="A personal GUI client for herdr.">
          <span className="font-mono text-xs text-muted-foreground">
            {health ? `${health.version} (${health.commit.slice(0, 8)})` : "…"}
          </span>
        </SettingsRow>
        <SettingsRow
          label="Design system"
          description="UI primitives and tokens from T3 Code (MIT)."
        >
          <span className="text-sm text-muted-foreground">T3 Code</span>
        </SettingsRow>
        <SettingsRow
          label="Terminal engine"
          description="libghostty-vt compiled to WASM (MIT)."
        >
          <span className="text-sm text-muted-foreground">Ghostty</span>
        </SettingsRow>
        <SettingsRow
          anchor="setting-license"
          label="License"
          description="hoxay is MIT licensed; third-party notices in THIRD_PARTY_NOTICES.md."
        >
          <span className="text-sm text-muted-foreground">MIT</span>
        </SettingsRow>
      </SettingsSection>
    </div>
  );
}

/* ------------------------------ modal view ----------------------------- */

export interface SettingsModalViewProps {
  /** Active section id (the route's `settings/<section>`). */
  section: SectionId;
  /** Nav search query — `searching` derives from it. */
  query: string;
  state: SettingsSectionState;
  actions: SettingsSectionActions;
  /** `MachineDialog` state — owned by the caller (container or
   *  fixture); `null` keeps the dialog closed. */
  machineDialog: MachineDialogState | null;
  onMachineDialogClose: () => void;
  /** `settingsChanged` — any persisted setting differs from defaults
   *  or appearance is non-system (drives Restore app defaults). */
  settingsChanged: boolean;
  onRestoreDefaults: () => void;
  onClose: () => void;
  /** `useNativeTitlebarHeight()` — CSS var only, 0 in fixtures. */
  titlebarHeight: number;
  /** Focus targets owned by the container ("/" shortcut, initial
   *  focus); optional in fixtures. */
  searchInputRef?: Ref<HTMLInputElement>;
  popupRef?: RefObject<HTMLDivElement | null>;
}

/** Pure render of the settings modal — section nav + search, header
 *  (breadcrumb, restore-defaults, close) and the active section page. */
export function SettingsModalView({
  section,
  query,
  state,
  actions,
  machineDialog,
  onMachineDialogClose,
  settingsChanged,
  onRestoreDefaults,
  onClose,
  titlebarHeight,
  searchInputRef,
  popupRef,
}: SettingsModalViewProps) {
  const active = SECTIONS.find((s) => s.id === section) ?? SECTIONS[0]!;
  const searching = query.trim().length > 0;
  const needle = query.trim().toLowerCase();
  const visibleSections = searching
    ? SECTIONS.filter((s) => s.label.toLowerCase().includes(needle))
    : SECTIONS;
  const settingResults = searching
    ? SETTING_SEARCH.filter(
        (r) =>
          r.label.toLowerCase().includes(needle) ||
          r.terms.toLowerCase().includes(needle) ||
          SECTIONS.find((s) => s.id === r.section)?.label.toLowerCase().includes(needle),
      )
    : [];

  const sectionPage = (() => {
    switch (active.id) {
      case "general":
        return <GeneralSectionView state={state} actions={actions} />;
      case "appearance":
        return <AppearanceSectionView state={state} actions={actions} />;
      case "connections":
        return (
          <ConnectionsSectionView
            state={state}
            actions={actions}
            machineDialog={machineDialog}
            onMachineDialogClose={onMachineDialogClose}
          />
        );
      case "terminal":
        return <TerminalSectionView state={state} actions={actions} />;
      case "diagnostics":
        return <DiagnosticsSectionView state={state} actions={actions} />;
      case "integrations":
        return <IntegrationsSectionView state={state} actions={actions} />;
      case "about":
        return <AboutSectionView state={state} />;
    }
  })();

  return (
    <DialogPrimitive.Root open onOpenChange={(o) => { if (!o) onClose(); }}>
      <DialogPrimitive.Portal>
        <DialogBackdrop />
        <DialogPrimitive.Viewport
          style={
            {
              "--app-modal-titlebar-height": `${titlebarHeight}px`,
              "--app-modal-top-inset": `max(env(safe-area-inset-top), ${titlebarHeight}px)`,
              "--app-modal-sm-top": `max(1.5rem, ${titlebarHeight}px)`,
            } as CSSProperties
          }
          className="fixed inset-0 z-50 flex items-center justify-center [-webkit-app-region:no-drag] sm:p-6 sm:pt-(--app-modal-sm-top) lg:p-10"
        >
          <DialogPrimitive.Popup
            ref={popupRef}
            initialFocus={popupRef}
            aria-label="Settings"
            data-app-modal=""
            className="relative flex size-full min-h-0 min-w-0 flex-col overflow-hidden bg-background max-sm:pt-(--app-modal-top-inset) max-sm:pb-safe text-foreground outline-none [-webkit-app-region:no-drag] max-sm:rounded-none sm:max-h-[60rem] sm:max-w-[72rem] sm:rounded-2xl sm:border sm:shadow-2xl/40"
          >
            <div
              aria-hidden
              className="absolute inset-x-0 top-0 hidden h-(--app-modal-titlebar-height) [-webkit-app-region:drag] max-sm:block"
            />
            <div className="relative flex min-h-0 flex-1">
              {/* Section nav — SettingsSidebarNav equivalent. */}
              <nav className="flex w-60 shrink-0 flex-col gap-1 overflow-y-auto border-r border-border bg-sidebar px-2 pt-2 pb-3 text-sidebar-foreground max-sm:hidden">
                <div className="flex h-8 items-center gap-2 rounded-md px-2 py-1.5 text-sm font-medium text-sidebar-muted-foreground hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-within:ring-1 focus-within:ring-inset focus-within:ring-ring/50">
                  <SearchIcon className="size-4 shrink-0 text-sidebar-muted-foreground/80" />
                  <SidebarInput
                    ref={searchInputRef}
                    type="text"
                    value={query}
                    onChange={(e) => actions.onQueryChange(e.currentTarget.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Escape") actions.onQueryChange("");
                    }}
                    placeholder="Search"
                    aria-label="Search settings"
                    className="min-w-0 flex-1"
                  />
                  {searching ? (
                    <Button
                      type="button"
                      size="icon-micro"
                      variant="ghost-muted"
                      className="shrink-0"
                      aria-label="Clear settings search"
                      onClick={actions.onClearSearch}
                    >
                      <XIcon className="size-3" />
                    </Button>
                  ) : (
                    <Kbd>/</Kbd>
                  )}
                </div>
                {searching && visibleSections.length === 0 && settingResults.length === 0 ? (
                  <p className="px-2 py-6 text-center text-xs text-sidebar-muted-foreground">
                    No settings found
                  </p>
                ) : null}
                <div className="mt-1 flex flex-col gap-1">
                  {visibleSections.map((s) => {
                    const Icon = s.icon;
                    const isActive = s.id === active.id;
                    return (
                      // oxlint-disable-next-line herdr-t3/no-raw-control -- ported T3 settings nav row; custom selected/hover chrome
                      <button
                        key={s.id}
                        type="button"
                        data-settings-section={s.id}
                        onClick={() => actions.onSectionSelect(s.id)}
                        className={cn(
                          "flex h-8 items-center gap-2 rounded-(--control-radius) py-1.5 ps-2.5 pe-2 text-left text-sm outline-none transition-colors",
                          isActive
                            ? "bg-sidebar-row-selected font-medium text-sidebar-foreground"
                            : "text-sidebar-muted-foreground/80 hover:bg-sidebar-row-hover hover:text-sidebar-foreground",
                        )}
                      >
                        <Icon className="size-4 shrink-0" />
                        <span className="min-w-0 flex-1 truncate">{s.label}</span>
                      </button>
                    );
                  })}
                  {settingResults.length > 0 ? (
                    <>
                      <p className="px-2 pb-0.5 pt-2 text-2xs font-medium text-sidebar-muted-foreground/70">
                        Settings
                      </p>
                      {settingResults.map((r) => {
                        const sectionLabel = SECTIONS.find((s) => s.id === r.section)?.label ?? "";
                        return (
                          // oxlint-disable-next-line herdr-t3/no-raw-control -- ported T3 settings search result row
                          <button
                            key={r.anchor}
                            type="button"
                            onClick={() => actions.onOpenSetting(r)}
                            className="flex h-8 items-center gap-2 rounded-(--control-radius) py-1.5 ps-2.5 pe-2 text-left text-sm text-sidebar-muted-foreground/80 outline-none transition-colors hover:bg-sidebar-row-hover hover:text-sidebar-foreground"
                          >
                            <Settings2Icon className="size-4 shrink-0" />
                            <span className="min-w-0 flex-1 truncate">{r.label}</span>
                            <span className="shrink-0 text-xs text-sidebar-muted-foreground/70">
                              {sectionLabel}
                            </span>
                          </button>
                        );
                      })}
                    </>
                  ) : null}
                </div>
              </nav>
              <div className="flex min-h-0 min-w-0 flex-1 flex-col">
                <header className="flex h-12 shrink-0 items-center gap-3 border-b border-border ps-5 pe-2">
                  {/* Mobile: section picker instead of breadcrumb. */}
                  <div className="flex min-w-0 items-center gap-1 sm:hidden">
                    <Button
                      size="icon-sm"
                      variant="ghost"
                      aria-label="Back to workspaces"
                      onClick={onClose}
                    >
                      <ArrowLeftIcon className="size-4" />
                    </Button>
                    <span className="text-sm font-medium text-foreground">{active.label}</span>
                  </div>
                  <nav
                    aria-label="Settings breadcrumb"
                    className="hidden min-w-0 sm:block"
                  >
                    <ol className="m-0 flex min-w-0 list-none items-center gap-2 p-0 text-sm sm:gap-3">
                      <li className="flex min-w-0 items-center font-medium text-muted-foreground">
                        <span className="block truncate">Settings</span>
                      </li>
                      <li aria-hidden className="flex shrink-0 items-center text-icon-muted">
                        /
                      </li>
                      <li
                        aria-current="page"
                        className="flex min-w-0 items-center font-medium text-foreground"
                      >
                        <span className="block truncate">{active.label}</span>
                      </li>
                    </ol>
                  </nav>
                  <div className="ms-auto flex shrink-0 items-center gap-1">
                    <Tooltip>
                      <TooltipTrigger
                        render={
                          <Button
                            size="xs"
                            variant="ghost"
                            disabled={!settingsChanged}
                            onClick={onRestoreDefaults}
                          />
                        }
                      >
                        <RotateCcwIcon className="mx-1 size-3.5" />
                        <span className="max-sm:sr-only">Restore app defaults</span>
                      </TooltipTrigger>
                      <TooltipPopup side="bottom">Reset all app settings to defaults</TooltipPopup>
                    </Tooltip>
                    <Tooltip>
                      <TooltipTrigger
                        render={
                          <Button
                            size="icon-sm"
                            variant="ghost"
                            aria-label="Close"
                            onClick={onClose}
                          />
                        }
                      >
                        <XIcon />
                      </TooltipTrigger>
                      <TooltipPopup side="bottom">Close (Esc)</TooltipPopup>
                    </Tooltip>
                  </div>
                </header>
                <div className="min-h-0 flex-1 overflow-y-auto">
                  <div className="mx-auto flex w-full max-w-4xl flex-col gap-8 px-5 pt-6 pb-12 sm:px-6">
                    {sectionPage}
                  </div>
                </div>
              </div>
            </div>
          </DialogPrimitive.Popup>
        </DialogPrimitive.Viewport>
      </DialogPrimitive.Portal>
    </DialogPrimitive.Root>
  );
}

/* ------------------------------- container ----------------------------- */

function useHealth() {
  const [health, setHealth] = useState<HealthResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [nonce, setNonce] = useState(0);
  useEffect(() => {
    let alive = true;
    fetchHealth()
      .then((h) => {
        if (!alive) return;
        setHealth(h);
        setError(null);
      })
      .catch((e: unknown) => {
        if (alive) setError(e instanceof Error ? e.message : String(e));
      });
    return () => {
      alive = false;
    };
  }, [nonce]);
  return { health, error, refresh: () => setNonce((n) => n + 1) };
}

function useAppearanceMode(): AppearanceMode {
  return useSyncExternalStore(
    (listener) => onAppearanceChange(listener),
    getAppearanceMode,
    getAppearanceMode,
  );
}

function useTerminalSettings(): TerminalSettings {
  return useSyncExternalStore(onTerminalSettingsChange, getTerminalSettings, getTerminalSettings);
}

function useNotificationsSettings() {
  return useSyncExternalStore(
    onNotificationsSettingsChange,
    getNotificationsSettings,
    getNotificationsSettings,
  );
}

function useGhosttyEngine() {
  return useSyncExternalStore(onGhosttyEngineStatus, ghosttyEngineStatus, ghosttyEngineStatus);
}

/** `settingsChanged` predicate — any persisted setting differs from its
 *  default, or the appearance mode is non-system. Shared by the
 *  container and the fixture. */
export function settingsDifferFromDefaults(
  terminal: TerminalSettings,
  general: GeneralSettings,
  appearance: AppearanceMode,
): boolean {
  return (
    terminal.fontFamily !== TERMINAL_DEFAULTS.fontFamily ||
    terminal.fontSize !== TERMINAL_DEFAULTS.fontSize ||
    terminal.lineHeight !== TERMINAL_DEFAULTS.lineHeight ||
    terminal.scrollbackLines !== TERMINAL_DEFAULTS.scrollbackLines ||
    terminal.copyOnSelect !== TERMINAL_DEFAULTS.copyOnSelect ||
    general.confirmCloseWorkspace !== GENERAL_DEFAULTS.confirmCloseWorkspace ||
    appearance !== "system"
  );
}

/**
 * Settings modal container — owns the route-derived section, the nav
 * search query, store subscriptions, the health probe, the machine
 * dialog and the restore-defaults/copy-report side effects, then
 * renders the pure `SettingsModalView`.
 */
export function SettingsModal() {
  const route = useRoute();
  const nativeTitlebarHeight = useNativeTitlebarHeight();
  const section = ((route.name === "settings" ? route.section : null) ?? "general") as SectionId;
  const active = SECTIONS.find((s) => s.id === section) ?? SECTIONS[0]!;
  const [query, setQuery] = useState("");
  const searchRef = useRef<HTMLInputElement>(null);
  const popupRef = useRef<HTMLDivElement>(null);
  const pendingScroll = useRef<string | null>(null);
  const [scrollNonce, setScrollNonce] = useState(0);
  const openSetting = (r: (typeof SETTING_SEARCH)[number]) => {
    pendingScroll.current = r.anchor;
    setScrollNonce((n) => n + 1);
    navigate(settingsHash(r.section));
  };
  useEffect(() => {
    const anchor = pendingScroll.current;
    if (!anchor) return;
    pendingScroll.current = null;
    // The section body mounts synchronously with the route; scroll on the
    // next frame so the row exists before measuring.
    const frame = requestAnimationFrame(() => {
      document.getElementById(anchor)?.scrollIntoView({ block: "center" });
    });
    return () => cancelAnimationFrame(frame);
  }, [active.id, scrollNonce]);

  const appearance = useAppearanceMode();
  const terminal = useTerminalSettings();
  const general = useSyncExternalStore(
    onGeneralSettingsChange,
    getGeneralSettings,
    getGeneralSettings,
  );
  const notifications = useNotificationsSettings();
  const [loginItem, setLoginItemState] = useState<LoginItemState | null>(null);
  const [machineDialog, setMachineDialog] = useState<MachineDialogState | null>(null);
  const bridge = useBridgeState();
  const machines = machineListOf(bridge);
  const { health, error: healthError, refresh: refreshHealth } = useHealth();
  const ghosttyEngine = useGhosttyEngine();
  const [motionDiagCopied, setMotionDiagCopied] = useState(false);

  // Integrations section (issue #1284): `integration.list` is per herdr
  // server, so the section carries a machine selector defaulting to the
  // local machine. Fetches happen on section open / machine change and
  // after every mutation — herdr's overlay refetches the same way.
  const [integrationMachine, setIntegrationMachine] = useState<string | null>(null);
  const [integrations, setIntegrations] = useState<IntegrationInfo[] | null>(null);
  const [integrationsLoading, setIntegrationsLoading] = useState(false);
  const [integrationsError, setIntegrationsError] = useState<string | null>(null);
  const [integrationsInstalling, setIntegrationsInstalling] = useState(false);
  const [integrationBusy, setIntegrationBusy] = useState<IntegrationTarget[]>([]);
  const [integrationMessages, setIntegrationMessages] = useState<string[]>([]);
  const effectiveIntegrationMachine =
    integrationMachine && machines.some((m) => m.id === integrationMachine)
      ? integrationMachine
      : machines.some((m) => m.id === LOCAL_MACHINE)
        ? LOCAL_MACHINE
        : (machines[0]?.id ?? LOCAL_MACHINE);
  const loadIntegrations = useCallback((machine: string) => {
    setIntegrationsLoading(true);
    setIntegrationsError(null);
    void callRpc<IntegrationListResult>(machine, "integration.list")
      .then((result) => setIntegrations(result.integrations))
      .catch((err) =>
        setIntegrationsError(err instanceof Error ? err.message : String(err)),
      )
      .finally(() => setIntegrationsLoading(false));
  }, []);
  useEffect(() => {
    if (active.id !== "integrations") return;
    setIntegrationMessages([]);
    loadIntegrations(effectiveIntegrationMachine);
  }, [active.id, effectiveIntegrationMachine, loadIntegrations]);
  const runIntegrationMutation = async (
    method: "integration.install" | "integration.uninstall",
    target: IntegrationTarget,
  ): Promise<string[]> => {
    setIntegrationBusy((prev) => [...prev, target]);
    try {
      const result = await callRpc<IntegrationMutationResult>(
        effectiveIntegrationMachine,
        method,
        { target },
      );
      return result.details.messages;
    } finally {
      setIntegrationBusy((prev) => prev.filter((t) => t !== target));
    }
  };
  const [configReload, setConfigReload] = useState<ConfigReloadState>({
    loading: false,
    report: null,
    error: null,
  });
  useEffect(() => {
    let alive = true;
    void getLoginItem().then((state) => {
      if (alive && state) setLoginItemState(state);
    });
    return () => {
      alive = false;
    };
  }, []);

  // T3's "Restore device defaults": disabled until a persisted setting
  // differs from its default; resets every app-owned setting at once.
  const settingsChanged = settingsDifferFromDefaults(terminal, general, appearance);
  const restoreDefaults = () => {
    setTerminalSettings(TERMINAL_DEFAULTS);
    setGeneralSettings(GENERAL_DEFAULTS);
    setAppearanceMode("system");
  };

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      // `settings.search` resolves through the canonical registry
      // (shared/keybinds.json, #1287) — bare "/" focuses the search.
      if (matchKeybind(event, "settings")?.action.id !== "settings.search") return;
      const target = event.target as HTMLElement | null;
      if (target && /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName)) return;
      event.preventDefault();
      searchRef.current?.focus();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const state: SettingsSectionState = {
    general,
    notifications,
    terminal,
    appearance,
    ghosttyActive: isGhosttyActive(),
    ghosttyThemeName: getGhosttyThemeName(),
    terminalBackground: getTerminalBackground(),
    loginItem,
    machines,
    bridgeConnection: bridge.connection,
    health,
    healthError,
    ghosttyEngine,
    motionDiagCopied,
    integrations: {
      machine: effectiveIntegrationMachine,
      list: integrations,
      loading: integrationsLoading,
      error: integrationsError,
      installing: integrationsInstalling,
      busyTargets: integrationBusy,
      messages: integrationMessages,
    },
    configReload,
  };

  const actions: SettingsSectionActions = {
    onQueryChange: setQuery,
    onClearSearch: () => {
      setQuery("");
      searchRef.current?.focus();
    },
    onSectionSelect: (id) => navigate(settingsHash(id)),
    onOpenSetting: openSetting,
    onLoginItemChange: (openAtLogin) => {
      void setLoginItem(openAtLogin).then((next) => {
        if (next) setLoginItemState(next);
      });
    },
    onConfirmCloseChange: (checked) =>
      setGeneralSettings({ confirmCloseWorkspace: checked }),
    onNotificationPositionChange: (position) =>
      setNotificationsSettings({ position }),
    onAppearanceModeChange: (mode) => setAppearanceMode(mode),
    onFontFamilyCommit: (value) => {
      if (value !== terminal.fontFamily) setTerminalSettings({ fontFamily: value });
    },
    onFontSizeChange: (value) => setTerminalSettings({ fontSize: value }),
    onLineHeightChange: (value) => setTerminalSettings({ lineHeight: value }),
    onScrollbackChange: (value) => setTerminalSettings({ scrollbackLines: value }),
    onCopyOnSelectChange: (checked) => setTerminalSettings({ copyOnSelect: checked }),
    onAddMachine: () => setMachineDialog({ mode: "add" }),
    onMachineConnect: (machine, action) => {
      void (action === "disconnect"
        ? machineDisconnect(machine.id)
        : machineConnect(machine.id));
    },
    onMachineEnableToggle: (machine) => {
      void machineUpdate(machine.id, { enabled: !machine.enabled });
    },
    onMachineDialog: setMachineDialog,
    onRefreshHealth: refreshHealth,
    onCopyMotionDiag: () => {
      void navigator.clipboard
        ?.writeText(formatVisibleAnimationDiagnostics(visibleAnimationDiagnostics()))
        .then(() => {
          setMotionDiagCopied(true);
          setTimeout(() => setMotionDiagCopied(false), 2000);
        })
        .catch(() => {});
    },
    onIntegrationMachineChange: (machineId) => {
      setIntegrationMachine(machineId);
      setIntegrationMessages([]);
    },
    onIntegrationRefresh: () => loadIntegrations(effectiveIntegrationMachine),
    onIntegrationInstallAll: () => {
      // herdr `install_recommended_integrations`: sequential per-target
      // installs, messages collected into the section's message list.
      const targets = (integrations ?? [])
        .filter(integrationNeedsInstall)
        .map((i) => i.target);
      if (targets.length === 0 || integrationsInstalling) return;
      setIntegrationsInstalling(true);
      setIntegrationMessages([]);
      void (async () => {
        const messages: string[] = [];
        for (const target of targets) {
          try {
            messages.push(
              ...(await runIntegrationMutation("integration.install", target)),
            );
          } catch (err) {
            messages.push(
              `${target}: ${err instanceof Error ? err.message : String(err)}`,
            );
          }
        }
        setIntegrationMessages(messages.slice(0, 6));
        setIntegrationsInstalling(false);
        loadIntegrations(effectiveIntegrationMachine);
      })();
    },
    onIntegrationInstall: (target) => {
      void runIntegrationMutation("integration.install", target)
        .then((messages) => {
          setIntegrationMessages((prev) => [...messages, ...prev].slice(0, 6));
          loadIntegrations(effectiveIntegrationMachine);
        })
        .catch((err) =>
          setIntegrationMessages((prev) =>
            [`${target}: ${err instanceof Error ? err.message : String(err)}`, ...prev].slice(0, 6),
          ),
        );
    },
    onIntegrationUninstall: (target) => {
      void runIntegrationMutation("integration.uninstall", target)
        .then((messages) => {
          setIntegrationMessages((prev) => [...messages, ...prev].slice(0, 6));
          loadIntegrations(effectiveIntegrationMachine);
        })
        .catch((err) =>
          setIntegrationMessages((prev) =>
            [`${target}: ${err instanceof Error ? err.message : String(err)}`, ...prev].slice(0, 6),
          ),
        );
    },
    onConfigReload: () => {
      setConfigReload((s) => ({ ...s, loading: true, error: null }));
      callRpc<ConfigReloadResult>(LOCAL_MACHINE, "server.reload_config")
        .then((report) =>
          setConfigReload({ loading: false, report, error: null }),
        )
        .catch((e: unknown) =>
          setConfigReload({
            loading: false,
            report: null,
            error: e instanceof Error ? e.message : String(e),
          }),
        );
    },
  };

  return (
    <SettingsModalView
      section={active.id}
      query={query}
      state={state}
      actions={actions}
      machineDialog={machineDialog}
      onMachineDialogClose={() => setMachineDialog(null)}
      settingsChanged={settingsChanged}
      onRestoreDefaults={restoreDefaults}
      onClose={closeSettings}
      titlebarHeight={nativeTitlebarHeight}
      searchInputRef={searchRef}
      popupRef={popupRef}
    />
  );
}

/* -------------------------------- fixture ------------------------------ */

export interface SettingsModalFixtureProps {
  /** Active section id — defaults to "general". */
  section?: string;
  /** Nav search query seed. */
  query?: string;
  /** Setting slices — merged over the TS defaults. */
  terminal?: Partial<TerminalSettings>;
  general?: Partial<GeneralSettings>;
  notifications?: Partial<NotificationsSettings>;
  appearance?: AppearanceMode;
  /** `isGhosttyActive()` snapshot. */
  ghosttyActive?: boolean;
  ghosttyThemeName?: string | null;
  /** `getTerminalBackground()` snapshot. */
  terminalBackground?: { opacity?: number; image?: GhosttyBackgroundImage | null } | null;
  loginItem?: LoginItemState | null;
  machines?: MachineInfo[];
  bridgeConnection?: BridgeConnection;
  health?: HealthResponse | null;
  healthError?: string | null;
  ghosttyEngine?: GhosttyEngineStatus;
  /** `server.reload_config` display state seed (issue #1281). */
  configReload?: ConfigReloadState;
  machineDialog?: MachineDialogState | null;
  /** `integration.list` payload for the integrations section. */
  integrations?: IntegrationInfo[] | null;
  /** Pre-seeded result messages for the integrations section. */
  integrationMessages?: string[];
  titlebarHeight?: number;
}

/**
 * Fixture wrapper — mounts `SettingsModalView` with prop-driven store
 * slices and local interactive state (section nav, search query,
 * settings edits, login item, machine enable, machine dialog, motion
 * report copy) so every modal branch renders without the router, the
 * settings stores or the desktop bridge.
 */
export function SettingsModalFixture({
  section: sectionProp = "general",
  query: queryProp = "",
  terminal: terminalProp,
  general: generalProp,
  notifications: notificationsProp,
  appearance: appearanceProp = "system",
  ghosttyActive = false,
  ghosttyThemeName = null,
  terminalBackground = null,
  loginItem = null,
  machines = [],
  bridgeConnection = "open",
  health = null,
  healthError = null,
  ghosttyEngine = "idle",
  configReload: configReloadProp,
  machineDialog: machineDialogProp = null,
  integrations = null,
  integrationMessages = [],
  titlebarHeight = 0,
}: SettingsModalFixtureProps) {
  const [section, setSection] = useState<SectionId>(
    (SECTIONS.find((s) => s.id === sectionProp)?.id ?? "general") as SectionId,
  );
  const [query, setQuery] = useState(queryProp);
  const [terminal, setTerminal] = useState<TerminalSettings>({
    ...TERMINAL_DEFAULTS,
    ...terminalProp,
  });
  const [general, setGeneral] = useState<GeneralSettings>({
    ...GENERAL_DEFAULTS,
    ...generalProp,
  });
  const [notifications, setNotifications] = useState<NotificationsSettings>({
    ...NOTIFICATIONS_DEFAULTS,
    ...notificationsProp,
  });
  const [appearance, setAppearance] = useState<AppearanceMode>(appearanceProp);
  const [loginItemState, setLoginItemState] = useState<LoginItemState | null>(loginItem);
  const [machineList, setMachineList] = useState<MachineInfo[]>(machines);
  const [machineDialog, setMachineDialog] = useState<MachineDialogState | null>(machineDialogProp);
  const [motionDiagCopied, setMotionDiagCopied] = useState(false);
  const [integrationMachine, setIntegrationMachine] = useState(
    machines.some((m) => m.id === LOCAL_MACHINE) ? LOCAL_MACHINE : (machines[0]?.id ?? LOCAL_MACHINE),
  );

  const settingsChanged = settingsDifferFromDefaults(terminal, general, appearance);

  const state: SettingsSectionState = {
    general,
    notifications,
    terminal,
    appearance,
    ghosttyActive,
    ghosttyThemeName,
    terminalBackground:
      terminalBackground === null
        ? { opacity: 1, image: null }
        : {
            opacity: terminalBackground.opacity ?? 1,
            image: terminalBackground.image ?? null,
          },
    loginItem: loginItemState,
    machines: machineList,
    bridgeConnection,
    health,
    healthError,
    ghosttyEngine,
    motionDiagCopied,
    integrations: {
      machine: integrationMachine,
      list: integrations,
      loading: false,
      error: null,
      installing: false,
      busyTargets: [],
      messages: integrationMessages,
    },
    configReload: configReloadProp ?? {
      loading: false,
      report: null,
      error: null,
    },
  };

  const actions: SettingsSectionActions = {
    onQueryChange: setQuery,
    onClearSearch: () => {
      setQuery("");
    },
    onSectionSelect: (id) => setSection(id),
    onOpenSetting: (r) => setSection(r.section),
    onLoginItemChange: (openAtLogin) =>
      setLoginItemState((prev) => (prev ? { ...prev, openAtLogin } : prev)),
    onConfirmCloseChange: (checked) =>
      setGeneral((g) => ({ ...g, confirmCloseWorkspace: checked })),
    onNotificationPositionChange: (position) =>
      setNotifications((n) => ({ ...n, position })),
    onAppearanceModeChange: (mode) => setAppearance(mode),
    onFontFamilyCommit: (value) =>
      setTerminal((t) => (value !== t.fontFamily ? { ...t, fontFamily: value } : t)),
    onFontSizeChange: (value) => setTerminal((t) => ({ ...t, fontSize: value })),
    onLineHeightChange: (value) => setTerminal((t) => ({ ...t, lineHeight: value })),
    onScrollbackChange: (value) => setTerminal((t) => ({ ...t, scrollbackLines: value })),
    onCopyOnSelectChange: (checked) => setTerminal((t) => ({ ...t, copyOnSelect: checked })),
    onAddMachine: () => setMachineDialog({ mode: "add" }),
    onMachineConnect: () => {},
    onMachineEnableToggle: (machine) =>
      setMachineList((list) =>
        list.map((m) => (m.id === machine.id ? { ...m, enabled: !m.enabled } : m)),
      ),
    onMachineDialog: setMachineDialog,
    onRefreshHealth: () => {},
    onCopyMotionDiag: () => {
      void navigator.clipboard
        ?.writeText(formatVisibleAnimationDiagnostics(visibleAnimationDiagnostics()))
        .then(() => {
          setMotionDiagCopied(true);
          setTimeout(() => setMotionDiagCopied(false), 2000);
        })
        .catch(() => {});
    },
    onIntegrationMachineChange: setIntegrationMachine,
    onIntegrationRefresh: () => {},
    onIntegrationInstallAll: () => {},
    onIntegrationInstall: () => {},
    onIntegrationUninstall: () => {},
    onConfigReload: () => {},
  };

  return (
    <SettingsModalView
      section={section}
      query={query}
      state={state}
      actions={actions}
      machineDialog={machineDialog}
      onMachineDialogClose={() => setMachineDialog(null)}
      settingsChanged={settingsChanged}
      onRestoreDefaults={() => {
        setTerminal(TERMINAL_DEFAULTS);
        setGeneral(GENERAL_DEFAULTS);
        setAppearance("system");
      }}
      onClose={() => {}}
      titlebarHeight={titlebarHeight}
    />
  );
}
