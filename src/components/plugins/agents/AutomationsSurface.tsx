/*
 * Automations surface (issues #361/#362, ADR-0011 boundary): the host's
 * `rebuildup.automations` plugin (`herdr-plugins.automations/v1` pinned
 * at rebuildup/hoxay-plugins@6c1cfa5, v0.7.0) owns scheduled and
 * event-triggered agent tasks. Task rows carry schedule/enabled/driver/
 * missed state plus lazily fetched run history, and the lifecycle
 * mutations `set-enabled`/`run-now`/`delete`/`reconcile` are offered
 * per host capability. Driver commands (`watch`/`tick`/`schedule`)
 * stay absent — they are long-running or execute prompts outside the
 * `plugin_call` envelope.
 *
 * Mutation gating: the v1 capability document has no
 * `mutation_commands` field, so `automationsSupportsMutation` requires
 * the command in the local AUTOMATIONS_MUTATION_COMMANDS allowlist AND
 * in the advertised flat `commands` list. Destructive mutations
 * (`set-enabled false`, `run-now`, `delete`) confirm through the shared
 * Dialog primitive first; every mutation refreshes the store and
 * surfaces `error.kind`/detail verbatim on failure.
 *
 * Derived `missed` run entries arrive with `run_id: null` and
 * `derived: true`; they are labelled as derived, never shown as
 * executed runs (contract §Run record).
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  CalendarClockIcon,
  ChevronDownIcon,
  HistoryIcon,
  PlayIcon,
  PowerIcon,
  Trash2Icon,
} from "lucide-react";

import { StatusBadge, type StatusBadgeStatus } from "../../ui/feedback/status-badge.tsx";
import { Button } from "../../ui/actions/button.tsx";
import { RefreshIcon } from "../../ui/actions/refresh-icon.tsx";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogTitle,
} from "../../ui/overlays/dialog.tsx";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../ui/overlays/tooltip.tsx";
import {
  SurfaceEmpty,
  SurfaceLoadingRows,
  SurfaceNote,
  SurfacePanelHeader,
} from "../surfaceLayout.tsx";
import { pushNotice } from "../../../shell/notifications/notices.ts";
import { cn } from "~/lib/prefs/shared.ts";
import {
  automationsCapability,
  automationsScheduleSummary,
  automationsSupportsMutation,
  classifyAutomationsError,
  deleteAutomationsTask,
  fetchAutomationsRuns,
  reconcileAutomations,
  refreshAutomations,
  runAutomationsTaskNow,
  setAutomationsTaskEnabled,
  useAutomationsState,
  type AutomationsCapability,
  type AutomationsMachineState,
  type AutomationsRun,
  type AutomationsTask,
  type AutomationsUnavailableReason,
} from "../../../shell/plugins/activity/automations.ts";

const UNAVAILABLE_LABELS: Record<AutomationsUnavailableReason, string> = {
  not_installed: "automations plugin not installed",
  disabled: "automations plugin disabled",
  incompatible: "automations contract incompatible",
  unreachable: "automations host unreachable",
  error: "automations unavailable",
};

/** Honest mutation failure text: classified reason + plugin detail verbatim. */
function mutationErrorText(error: unknown): string {
  const classified = classifyAutomationsError(error);
  return `${classified.reason}${classified.detail ? ` — ${classified.detail}` : ""}`;
}

function formatTime(iso: string | null): string {
  if (iso === null) return "—";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleString();
}

function driverStatus(state: string): StatusBadgeStatus {
  switch (state) {
    case "os-scheduler":
    case "watch":
      return "ok";
    case "install_failed":
      return "error";
    case "stale":
      return "warning";
    default:
      return "neutral";
  }
}

function runStatus(status: string): StatusBadgeStatus {
  switch (status) {
    case "success":
      return "ok";
    case "failed":
      return "error";
    case "missed":
    case "skipped":
      return "warning";
    case "running":
    case "scheduled":
      return "info";
    default:
      return "neutral";
  }
}

function destinationSummary(task: AutomationsTask): string {
  const d = task.destination;
  if (d.kind === "pane") return d.pane_id !== null ? `pane ${d.pane_id}` : "pane (unknown)";
  if (d.kind === "launch") {
    const parts = [d.agent ?? "agent", d.surface ?? "surface"].filter((p) => p !== "");
    return parts.length > 0 ? parts.join(" → ") : "launch";
  }
  return d.kind;
}

/* --------------------------- run history ------------------------------- */

function RunRow({ run }: { run: AutomationsRun }) {
  return (
    <div className="flex min-w-0 items-center gap-2 rounded-sm px-1.5 py-1 text-xs">
      <StatusBadge size="sm" status={runStatus(run.status)}>
        {run.status}
      </StatusBadge>
      {run.derived ? (
        <StatusBadge size="sm" status="neutral">
          derived
        </StatusBadge>
      ) : null}
      <span className="shrink-0 text-muted-foreground">{run.trigger}</span>
      <span className="min-w-0 flex-1 truncate text-muted-foreground">
        {run.scheduled_for !== null
          ? `for ${formatTime(run.scheduled_for)}`
          : formatTime(run.created_at)}
        {run.finished_at !== null ? ` → ${formatTime(run.finished_at)}` : ""}
      </span>
      {run.agent_status !== null ? (
        <span className="shrink-0 text-muted-foreground">agent: {run.agent_status}</span>
      ) : null}
      {run.error_code !== null ? (
        <span className="min-w-0 truncate text-destructive">
          {run.error_code}
          {run.error_message !== null ? ` — ${run.error_message}` : ""}
        </span>
      ) : null}
      {run.result_summary !== null ? (
        <span className="min-w-0 flex-1 truncate text-muted-foreground/70">
          {run.result_summary}
        </span>
      ) : null}
    </div>
  );
}

/** Resolved run-history slot for one expanded task — the container
 * fetches `runs --task <id> --limit 20` lazily; the fixture injects the
 * same shape directly (issue #939). `undefined` reads as loading, the
 * same state the container writes before the first fetch resolves. */
export type AutomationsRunsView =
  | { status: "loading" }
  | { status: "ready"; runs: AutomationsRun[] }
  | { status: "error"; error: string };

function TaskRunsView({ runs }: { runs: AutomationsRunsView | undefined }) {
  if (runs === undefined || runs.status === "loading") {
    return <SurfaceLoadingRows label="Loading runs…" rows={3} className="px-2 py-1" />;
  }
  if (runs.status === "error") {
    return (
      <SurfaceNote tone="error" className="px-2 py-1">
        runs unavailable: {runs.error}
      </SurfaceNote>
    );
  }
  if (runs.runs.length === 0) {
    return <SurfaceNote className="px-2 py-1">no runs recorded</SurfaceNote>;
  }
  return (
    <div className="flex flex-col gap-0.5 pb-1">
      {runs.runs.map((run, index) => (
        <RunRow
          key={run.run_id ?? `derived-${run.task_id}-${run.scheduled_for ?? index}`}
          run={run}
        />
      ))}
    </div>
  );
}

/* ------------------------- task mutations ------------------------------ */

/** `PendingMutation` — the confirm-gated lifecycle mutations. */
export type PendingMutation = "disable" | "run-now" | "delete";

/** The open mutation confirm — task identity + kind. */
export interface PendingAutomation {
  taskId: string;
  kind: PendingMutation;
}

const PENDING_COPY: Record<
  PendingMutation,
  { title: string; description: (task: AutomationsTask) => string; confirm: string }
> = {
  disable: {
    title: "Disable task?",
    description: (task) =>
      `"${task.name}" stops firing. Owed missed occurrences are materialized as missed runs before the enabled window closes — they will not silently forgive.`,
    confirm: "Disable",
  },
  "run-now": {
    title: "Run task now?",
    description: (task) =>
      `Creates a manual run of "${task.name}" and delivers its prompt to ${destinationSummary(task)} immediately, outside the schedule.`,
    confirm: "Run now",
  },
  delete: {
    title: "Delete task?",
    description: (task) =>
      `"${task.name}" and all of its run records are removed permanently. This cannot be undone.`,
    confirm: "Delete",
  },
};

function TaskActionsView({
  task,
  cap,
  pendingKind,
  busy,
  onPendingMutation,
  onEnableTask,
  onConfirmPending,
  onCancelPending,
}: {
  task: AutomationsTask;
  cap: AutomationsCapability | null | undefined;
  /** The open confirm kind when it targets THIS task, else null. */
  pendingKind: PendingMutation | null;
  busy: boolean;
  onPendingMutation: (task: AutomationsTask, kind: PendingMutation) => void;
  onEnableTask: (task: AutomationsTask) => void;
  onConfirmPending: () => void;
  onCancelPending: () => void;
}) {
  const canSetEnabled = automationsSupportsMutation(cap, "set-enabled");
  const canRunNow = automationsSupportsMutation(cap, "run-now");
  const canDelete = automationsSupportsMutation(cap, "delete");

  // `cap === undefined` means the probe is still in flight; `null` means
  // the plugin is unavailable — in both cases no mutation control renders.
  if (cap === undefined || cap === null) return null;
  if (canSetEnabled !== true && canRunNow !== true && canDelete !== true) {
    return null;
  }

  const copy = pendingKind !== null ? PENDING_COPY[pendingKind] : null;

  return (
    <div className="flex flex-col gap-1 px-2 pb-1.5">
      <div className="flex items-center gap-1">
        {canSetEnabled === true ? (
          task.enabled ? (
            <Button
              size="xs"
              variant="ghost-muted"
              disabled={busy}
              onClick={() => onPendingMutation(task, "disable")}
            >
              <PowerIcon />
              Disable
            </Button>
          ) : (
            <Button
              size="xs"
              variant="ghost-muted"
              disabled={busy}
              onClick={() => onEnableTask(task)}
            >
              <PowerIcon />
              Enable
            </Button>
          )
        ) : null}
        {canRunNow === true ? (
          <Button
            size="xs"
            variant="ghost-muted"
            disabled={busy}
            onClick={() => onPendingMutation(task, "run-now")}
          >
            <PlayIcon />
            Run now
          </Button>
        ) : null}
        {canDelete === true ? (
          <Button
            size="xs"
            variant="ghost-destructive"
            disabled={busy}
            onClick={() => onPendingMutation(task, "delete")}
          >
            <Trash2Icon />
            Delete
          </Button>
        ) : null}
        {busy ? <span className="text-xs text-muted-foreground">working…</span> : null}
      </div>

      <Dialog
        open={pendingKind !== null}
        onOpenChange={(open) => {
          if (!open && !busy) onCancelPending();
        }}
      >
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle>{copy?.title}</DialogTitle>
            <DialogDescription>{copy?.description(task)}</DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={onCancelPending}
            >
              Cancel
            </Button>
            <Button
              size="sm"
              variant={pendingKind === "delete" ? "destructive" : "default"}
              disabled={busy || pendingKind === null}
              onClick={onConfirmPending}
            >
              {busy ? "Working…" : copy?.confirm}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}

/* ------------------------------ task row ------------------------------- */

function TaskRowView({
  task,
  cap,
  expanded,
  runs,
  pendingKind,
  busy,
  onToggleTask,
  onPendingMutation,
  onEnableTask,
  onConfirmPending,
  onCancelPending,
}: {
  task: AutomationsTask;
  cap: AutomationsCapability | null | undefined;
  expanded: boolean;
  runs: AutomationsRunsView | undefined;
  pendingKind: PendingMutation | null;
  busy: boolean;
  onToggleTask: (taskId: string) => void;
  onPendingMutation: (task: AutomationsTask, kind: PendingMutation) => void;
  onEnableTask: (task: AutomationsTask) => void;
  onConfirmPending: () => void;
  onCancelPending: () => void;
}) {
  const schedule = automationsScheduleSummary(task.schedule);
  return (
    <div className="rounded-md border border-border/60">
      {/* oxlint-disable-next-line herdr-t3/no-raw-control -- composite disclosure row (chevron + badges), same pattern as ProjectsSurface rows */}
      <button
        type="button"
        aria-expanded={expanded}
        onClick={() => onToggleTask(task.task_id)}
        className="flex w-full min-w-0 items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs outline-none hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring"
      >
        <ChevronDownIcon
          aria-hidden
          className={cn(
            "size-3 shrink-0 text-muted-foreground transition-transform",
            !expanded && "-rotate-90",
          )}
        />
        <CalendarClockIcon className="size-3.5 shrink-0 text-muted-foreground" />
        <span className="min-w-0 flex-1">
          <span className="flex min-w-0 items-baseline gap-2">
            <span className="truncate text-sm font-medium">{task.name}</span>
            <span className="truncate text-2xs text-muted-foreground">{schedule}</span>
          </span>
          <span className="flex min-w-0 items-center gap-2 text-2xs text-muted-foreground/70">
            <span className="truncate">{destinationSummary(task)}</span>
            <span className="shrink-0">
              next {task.next_run_at !== null ? formatTime(task.next_run_at) : "—"}
            </span>
            <span className="shrink-0">{task.run_count} run{task.run_count === 1 ? "" : "s"}</span>
          </span>
        </span>
        {task.missed_total > 0 ? (
          <StatusBadge size="sm" status="warning">
            {task.missed_total} missed{task.missed_truncated ? "+" : ""}
          </StatusBadge>
        ) : null}
        <StatusBadge size="sm" status={task.enabled ? "ok" : "neutral"}>
          {task.enabled ? "enabled" : "disabled"}
        </StatusBadge>
        <StatusBadge size="sm" status={driverStatus(task.driver.state)}>
          {task.driver.state}
        </StatusBadge>
      </button>
      {task.driver.detail !== null && task.driver.detail !== "" ? (
        <Tooltip>
          <TooltipTrigger
            render={
              <p className="truncate px-8 pb-1 text-2xs text-muted-foreground/70">
                driver: {task.driver.detail}
              </p>
            }
          />
          <TooltipPopup side="bottom" className="max-w-64">
            {task.driver.detail}
          </TooltipPopup>
        </Tooltip>
      ) : null}
      <TaskActionsView
        task={task}
        cap={cap}
        pendingKind={pendingKind}
        busy={busy}
        onPendingMutation={onPendingMutation}
        onEnableTask={onEnableTask}
        onConfirmPending={onConfirmPending}
        onCancelPending={onCancelPending}
      />
      {expanded ? <TaskRunsView runs={runs} /> : null}
    </div>
  );
}

/* -------------------------------- surface ------------------------------ */

/** Props the pure view needs — the container resolves them from the
 * store + local state; `AutomationsSurfaceFixture` injects them
 * directly for story evidence (issue #939). `cap` is the surface's
 * standalone `automationsCapability` probe: `undefined` = probing,
 * `null` = unavailable, object = resolved document. `expandedTasks`
 * holds task ids; `runsByTask` is keyed by task id for the CURRENT
 * machine (the container namespaces its fetch cache by machine). */
export interface AutomationsSurfaceViewProps {
  state: AutomationsMachineState;
  cap: AutomationsCapability | null | undefined;
  refreshing: boolean;
  reconcileBusy: boolean;
  expandedTasks: ReadonlySet<string>;
  runsByTask: Readonly<Record<string, AutomationsRunsView>>;
  pending: PendingAutomation | null;
  busyTaskId: string | null;
  onRefresh: () => void;
  onReconcile: () => void;
  onToggleTask: (taskId: string) => void;
  onPendingMutation: (task: AutomationsTask, kind: PendingMutation) => void;
  onEnableTask: (task: AutomationsTask) => void;
  onConfirmPending: () => void;
  onCancelPending: () => void;
}

export function AutomationsSurfaceView({
  state,
  cap,
  refreshing,
  reconcileBusy,
  expandedTasks,
  runsByTask,
  pending,
  busyTaskId,
  onRefresh,
  onReconcile,
  onToggleTask,
  onPendingMutation,
  onEnableTask,
  onConfirmPending,
  onCancelPending,
}: AutomationsSurfaceViewProps) {
  const canReconcile = automationsSupportsMutation(cap, "reconcile");

  return (
    <div className="flex h-full min-h-0 flex-col">
      <DialogPanel scrollAreaClassName="min-h-0 flex-1">
        <SurfacePanelHeader
          title="Automations"
          description="Scheduled and event-triggered agent tasks from the rebuildup.automations plugin. Lifecycle actions go through plugin_call; drivers (OS scheduler/watch) run on the host."
          actions={
            <>
              {canReconcile === true ? (
                <Button
                  size="icon-xs"
                  variant="ghost"
                  onClick={onReconcile}
                  disabled={reconcileBusy}
                  title="Materialize derived missed occurrences into run records"
                  aria-label="Reconcile missed runs"
                >
                  <HistoryIcon className={reconcileBusy ? "animate-pulse" : undefined} />
                </Button>
              ) : null}
              <Button
                size="icon-xs"
                variant="ghost"
                onClick={onRefresh}
                disabled={refreshing}
                aria-label="Refresh automations"
              >
                <RefreshIcon refreshing={refreshing} />
              </Button>
            </>
          }
        />

        {state.status.kind === "loading" && state.tasks.length === 0 ? (
          <SurfaceLoadingRows label="Loading automations…" />
        ) : null}
        {state.status.kind === "unavailable" ? (
          <SurfaceNote>
            {UNAVAILABLE_LABELS[state.status.reason]}
            {state.status.detail ? ` — ${state.status.detail}` : ""}
            {state.tasks.length > 0 ? " (showing last known tasks)" : ""}
          </SurfaceNote>
        ) : null}

        {state.status.kind === "ready" && state.tasks.length === 0 ? (
          <SurfaceEmpty title="No scheduled tasks" />
        ) : null}

        {state.tasks.length > 0 ? (
          <div className="flex flex-col gap-1">
            {state.tasks.map((task) => (
              <TaskRowView
                key={task.task_id}
                task={task}
                cap={cap}
                expanded={expandedTasks.has(task.task_id)}
                runs={runsByTask[task.task_id]}
                pendingKind={
                  pending !== null && pending.taskId === task.task_id ? pending.kind : null
                }
                busy={busyTaskId === task.task_id}
                onToggleTask={onToggleTask}
                onPendingMutation={onPendingMutation}
                onEnableTask={onEnableTask}
                onConfirmPending={onConfirmPending}
                onCancelPending={onCancelPending}
              />
            ))}
          </div>
        ) : null}
      </DialogPanel>
    </div>
  );
}

/* ------------------------------ container ------------------------------ */

/** Run-history cache key — namespaced by machine so a machine switch
 * reads as "loading" and refetches, the `TaskRuns` `requestKey` guard
 * equivalent (issue #939 review: per-row state used to reset on
 * unmount; the surface-level cache must not leak runs across hosts). */
function runsKey(machine: string, taskId: string): string {
  return `${machine} ${taskId}`;
}

const EMPTY_TASK_SET: ReadonlySet<string> = new Set<string>();

export function AutomationsSurface({ machine }: { machine: string }) {
  const state = useAutomationsState(machine);
  // Capability probe results are keyed by machine so a switch reads as
  // "probing" (undefined) without a synchronous reset in the effect.
  const [capResult, setCapResult] = useState<{
    machine: string;
    cap: AutomationsCapability | null;
  } | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [reconcileBusy, setReconcileBusy] = useState(false);
  // Expansion is keyed by machine (the fetch-state keyed-by-request
  // identity pattern, conformance-audit §4.5): a machine switch reads
  // as collapsed without a synchronous reset inside an effect, and the
  // per-row `expanded` useState reset on unmount is preserved.
  const [expansion, setExpansion] = useState<{
    machine: string;
    tasks: ReadonlySet<string>;
  }>({ machine, tasks: new Set<string>() });
  const expandedTasks =
    expansion.machine === machine ? expansion.tasks : EMPTY_TASK_SET;
  const [runsByKey, setRunsByKey] = useState<
    Readonly<Record<string, AutomationsRunsView>>
  >({});
  const [pending, setPending] = useState<PendingAutomation | null>(null);
  const [busyTaskId, setBusyTaskId] = useState<string | null>(null);
  // Per-key fetch generation: a collapse deletes the runs entry and a
  // re-expand bumps the seq, so a late `runs` result for a stale
  // request is dropped — the TS `cancelled` flag equivalent.
  const runsSeq = useRef(new Map<string, number>());

  const cap =
    capResult !== null && capResult.machine === machine
      ? capResult.cap
      : undefined;

  // The view's `runsByTask` — current machine's slice of the cache,
  // keyed back to task ids.
  const runsByTask = useMemo(() => {
    const out: Record<string, AutomationsRunsView> = {};
    for (const taskId of expandedTasks) {
      const entry = runsByKey[runsKey(machine, taskId)];
      if (entry !== undefined) out[taskId] = entry;
    }
    return out;
  }, [runsByKey, expandedTasks, machine]);

  useEffect(() => {
    let cancelled = false;
    automationsCapability(machine).then((next) => {
      if (!cancelled) setCapResult({ machine, cap: next });
    });
    return () => {
      cancelled = true;
    };
  }, [machine]);

  const refresh = useCallback(() => {
    setRefreshing(true);
    void refreshAutomations(machine).finally(() => setRefreshing(false));
  }, [machine]);

  const reconcile = useCallback(() => {
    setReconcileBusy(true);
    void reconcileAutomations(machine)
      .then(async (materialized) => {
        // Plugin-reported count only — never an invented number.
        pushNotice({
          kind: "info",
          title:
            materialized === 0
              ? "Reconcile: no missed runs to materialize"
              : `Reconcile: ${materialized} missed run${materialized === 1 ? "" : "s"} materialized`,
        });
        await refreshAutomations(machine);
      })
      .catch((e: unknown) => {
        pushNotice({
          kind: "error",
          title: "Reconcile failed",
          body: mutationErrorText(e),
        });
      })
      .finally(() => setReconcileBusy(false));
  }, [machine]);

  // The store refreshes on bridge traffic; a manual refresh covers the
  // case where the surface opened before the first resolution.
  useEffect(() => {
    if (state.status.kind === "loading") void refreshAutomations(machine);
  }, [machine, state.status.kind]);

  // Disclosure toggle + lazy run history in one handler (event-handler
  // setState, no set-state-in-effect): expanding marks the
  // machine-namespaced key `loading` and fetches `runs --task <id>
  // --limit 20`; collapsing drops the entry and invalidates any
  // in-flight fetch — the `TaskRuns` mount/unmount + `cancelled`
  // semantics.
  const toggleTask = useCallback(
    (taskId: string) => {
      const key = runsKey(machine, taskId);
      if (expandedTasks.has(taskId)) {
        setExpansion((prev) => {
          const base = prev.machine === machine ? prev.tasks : EMPTY_TASK_SET;
          const next = new Set(base);
          next.delete(taskId);
          return { machine, tasks: next };
        });
        runsSeq.current.set(key, (runsSeq.current.get(key) ?? 0) + 1);
        setRunsByKey((prev) => {
          if (!(key in prev)) return prev;
          const next = { ...prev };
          delete next[key];
          return next;
        });
        return;
      }
      setExpansion((prev) => {
        const base = prev.machine === machine ? prev.tasks : EMPTY_TASK_SET;
        return { machine, tasks: new Set(base).add(taskId) };
      });
      const seq = (runsSeq.current.get(key) ?? 0) + 1;
      runsSeq.current.set(key, seq);
      setRunsByKey((prev) => ({ ...prev, [key]: { status: "loading" } }));
      void fetchAutomationsRuns(machine, { taskId, limit: 20 })
        .then((runs) => {
          setRunsByKey((prev) =>
            runsSeq.current.get(key) === seq
              ? { ...prev, [key]: { status: "ready", runs } }
              : prev,
          );
        })
        .catch((e: unknown) => {
          const detail = classifyAutomationsError(e).detail;
          setRunsByKey((prev) =>
            runsSeq.current.get(key) === seq
              ? { ...prev, [key]: { status: "error", error: detail } }
              : prev,
          );
        });
    },
    [machine, expandedTasks],
  );

  const runMutation = useCallback(
    async (action: () => Promise<unknown>, done: string, taskId: string) => {
      setBusyTaskId(taskId);
      try {
        await action();
        // Mutation outcomes surface as toasts (T3 toastManager pattern,
        // issue #428) instead of inline banners.
        pushNotice({ kind: "info", title: done });
        // The plugin resolves derived fields at read time; a refresh can
        // never show stale next_run_at/driver/missed state.
        await refreshAutomations(machine);
      } catch (e: unknown) {
        pushNotice({
          kind: "error",
          title: "Mutation failed",
          body: mutationErrorText(e),
        });
      } finally {
        setBusyTaskId(null);
        setPending(null);
      }
    },
    [machine],
  );

  const confirmPending = useCallback(() => {
    const current = pending;
    if (current === null) return;
    switch (current.kind) {
      case "disable":
        void runMutation(
          () => setAutomationsTaskEnabled(machine, current.taskId, false),
          "task disabled",
          current.taskId,
        );
        break;
      case "run-now":
        void runMutation(
          () => runAutomationsTaskNow(machine, current.taskId),
          "manual run recorded",
          current.taskId,
        );
        break;
      case "delete":
        void runMutation(
          () => deleteAutomationsTask(machine, current.taskId),
          "task deleted",
          current.taskId,
        );
        break;
    }
  }, [pending, machine, runMutation]);

  const onPendingMutation = useCallback((task: AutomationsTask, kind: PendingMutation) => {
    setPending({ taskId: task.task_id, kind });
  }, []);

  const onEnableTask = useCallback(
    (task: AutomationsTask) => {
      void runMutation(
        () => setAutomationsTaskEnabled(machine, task.task_id, true),
        "task enabled",
        task.task_id,
      );
    },
    [machine, runMutation],
  );

  const onCancelPending = useCallback(() => {
    setPending(null);
  }, []);

  return (
    <AutomationsSurfaceView
      state={state}
      cap={cap}
      refreshing={refreshing}
      reconcileBusy={reconcileBusy}
      expandedTasks={expandedTasks}
      runsByTask={runsByTask}
      pending={pending}
      busyTaskId={busyTaskId}
      onRefresh={refresh}
      onReconcile={reconcile}
      onToggleTask={toggleTask}
      onPendingMutation={onPendingMutation}
      onEnableTask={onEnableTask}
      onConfirmPending={confirmPending}
      onCancelPending={onCancelPending}
    />
  );
}

/** Story fixture (issue #939): mounts the real `AutomationsSurfaceView`
 * with prop-driven store/capability/expansion/runs/mutation state —
 * bridge, `plugin_call` fetches, the store refresh and mutation
 * dispatch are bypassed. `commands`/`schedules`/`reservedSchedules`
 * are Sets in the model but arrive as JSON arrays; normalize them for
 * `automationsSupportsMutation` parity. `expandedTasks` likewise
 * arrives as an array and becomes the view's Set; expansion toggles
 * locally so disclosure clicks behave, while `runsByTask` stays
 * prop-driven (the fixture cannot fetch). */
export function AutomationsSurfaceFixture(props: AutomationsSurfaceViewProps) {
  const cap = props.cap;
  const normalizedCap =
    cap === null || cap === undefined
      ? cap
      : {
          ...cap,
          commands: new Set(
            Array.isArray(cap.commands)
              ? (cap.commands as unknown as string[])
              : [],
          ),
          schedules: new Set(
            Array.isArray(cap.schedules)
              ? (cap.schedules as unknown as string[])
              : [],
          ),
          reservedSchedules: new Set(
            Array.isArray(cap.reservedSchedules)
              ? (cap.reservedSchedules as unknown as string[])
              : [],
          ),
        };
  const [expandedTasks, setExpandedTasks] = useState<ReadonlySet<string>>(
    () =>
      new Set(
        Array.isArray(props.expandedTasks)
          ? (props.expandedTasks as unknown as string[])
          : props.expandedTasks,
      ),
  );
  const [pending, setPending] = useState<PendingAutomation | null>(props.pending);
  const [busyTaskId, setBusyTaskId] = useState<string | null>(props.busyTaskId);

  return (
    <AutomationsSurfaceView
      {...props}
      cap={normalizedCap}
      expandedTasks={expandedTasks}
      pending={pending}
      busyTaskId={busyTaskId}
      onRefresh={() => {}}
      onReconcile={() => {}}
      onToggleTask={(taskId) =>
        setExpandedTasks((prev) => {
          const next = new Set(prev);
          if (next.has(taskId)) {
            next.delete(taskId);
          } else {
            next.add(taskId);
          }
          return next;
        })
      }
      onPendingMutation={(task, kind) => setPending({ taskId: task.task_id, kind })}
      onEnableTask={() => {}}
      onConfirmPending={() => {
        setPending(null);
        setBusyTaskId(null);
      }}
      onCancelPending={() => setPending(null)}
    />
  );
}
