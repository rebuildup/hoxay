/*
 * Project Scripts surface (issue #253, ADR-0014): consumes
 * `herdr-plugins.projects/v1` through `plugin_call` only — the plugin
 * owns the registry, script resolution, and run records; this surface
 * lists definitions, runs/stops explicitly, and shows results/logs.
 *
 * Honest-state rules:
 * - `running` does not mean the process is alive; records render exactly
 *   as the plugin returns them and are never upgraded to `success`.
 * - `stopping`/`stop_unconfirmed` are in-flight stop confirmation
 *   states (schema v2, ADR-0015): warning badges, never success or a
 *   plain failure; `results`/`logs` may still promote them to
 *   `stopped`. `stale_pane` stop outcomes are labelled distinctly —
 *   ownership re-validation failed and no pane was touched.
 * - `runOnWorktreeCreate`/`runOnSettle`/`stopOnSettle` have no upstream
 *   execution mapping (hoxay-plugins#60): shown as inert "not wired"
 *   metadata, never as active triggers.
 * - Multi-repo `scripts run` without `--repo` fails `repo_ambiguous`;
 *   the repo selector is explicit and nothing is auto-picked.
 *
 * Composition follows the T3 Code settings/scheduled-tasks idiom
 * (issue #410, docs/design/ux/conformance-audit.md): `SurfaceSection`
 * headers, grouped `SurfaceGroup`/`SurfaceRow` lists, `Skeleton`
 * loading rows, row-level title/description empty and error states,
 * and transient mutation feedback through the shared toast store
 * (`pushNotice`) instead of inline banners.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { RefreshIcon } from "../../ui/actions/refresh-icon.tsx";

import { StatusBadge, type StatusBadgeStatus } from "../../ui/feedback/status-badge.tsx";
import { Button } from "../../ui/actions/button.tsx";
import { DialogPanel } from "../../ui/overlays/dialog.tsx";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "../../ui/fields/select.tsx";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../ui/overlays/tooltip.tsx";
import {
  SurfaceGroup,
  SurfaceLoadingRow,
  SurfaceRow,
  SurfaceSection,
  SurfaceSkeletonRows,
} from "../surfaceLayout.tsx";
import { pushNotice } from "../../../shell/notifications/notices.ts";
import {
  classifyProjectScriptsError,
  fetchProjectsList,
  fetchProjectScriptsList,
  fetchScriptLogs,
  fetchScriptResults,
  isActiveScriptRunResult,
  projectScriptsCapability,
  repoAmbiguousRepoRoots,
  runProjectScript,
  stopProjectScripts,
  type ProjectScript,
  type ProjectScriptShell,
  type ProjectSummary,
  type ProjectsCapability,
  type ProjectsError,
  type ProjectsListResult,
  type ProjectScriptsListResult,
  type ScriptLogsResult,
  type ScriptRun,
  type ScriptRunOutcome,
} from "../../../shell/plugins/code/projectScripts.ts";

const UNAVAILABLE_LABELS: Record<string, string> = {
  not_installed: "projects plugin not installed",
  disabled: "projects plugin disabled",
  incompatible: "projects contract incompatible",
  unreachable: "projects host unreachable",
  error: "projects unavailable",
};

const PLUGIN_ERROR_LABELS: Record<string, string> = {
  project_not_found: "project not found",
  project_exists: "project id already exists",
  repo_already_registered: "repo already registered to another project",
  repo_not_found: "repo not found",
  invalid_project_id: "invalid project id",
  settings_key_not_allowed: "settings key not allowed",
  t3json_invalid: "invalid t3.json",
  invalid_script_list: "invalid script list",
  unknown_script: "unknown script",
  ambiguous_script: "ambiguous script name",
  no_repos: "project has no repos",
  repo_ambiguous: "repo required — pick one explicitly",
  ambiguous_run: "ambiguous run id",
  run_not_found: "run not found",
  no_running_runs: "no running runs",
  script_run_error: "script run error",
  // Shell-family resolution (#67): both abort BEFORE injection — the
  // pane is closed and NO run record is persisted, so these are run
  // request failures, never recorded run failures.
  shell_unknown: "detected shell is not supported (fish/nu/…) — pick a shell explicitly",
  not_a_shell: "pane is not running a supported shell — pick a shell explicitly",
  invalid_shell: "invalid --shell value",
  not_a_repo: "not a git repository",
  bare_repo: "bare repository (no work tree)",
  git_missing: "git not found on the host",
  timeout: "git command timed out",
  git_error: "git error",
  usage: "invalid arguments",
  plugin_error: "projects plugin error",
};

function pluginErrorLabel(code: string): string {
  return PLUGIN_ERROR_LABELS[code] ?? `projects error (${code})`;
}

/** One-line classified reason for a failed plugin call. */
function projectsErrorText(error: unknown): string {
  const classified: ProjectsError = classifyProjectScriptsError(error);
  if (classified.kind === "unavailable") {
    return (
      UNAVAILABLE_LABELS[classified.reason] ??
      UNAVAILABLE_LABELS["error"] ??
      "projects unavailable"
    );
  }
  return `${pluginErrorLabel(classified.code)}${classified.detail ? ` — ${classified.detail}` : ""}`;
}

/** True when the host advertises `command`; null cap = still probing. */
function supports(cap: ProjectsCapability | null | undefined, command: string): boolean | null {
  if (cap === undefined) return null;
  if (cap === null) return false;
  return cap.commands.has(command);
}

/** Same probe against `mutation_commands` command+subcommand pairs. */
function supportsMutation(
  cap: ProjectsCapability | null | undefined,
  command: string,
): boolean | null {
  if (cap === undefined) return null;
  if (cap === null) return false;
  return cap.mutationCommands.has(command);
}

const UNSUPPORTED_TEXT = "not supported by this plugin version";

function formatTime(iso: string | null): string {
  if (iso === null || iso === "") return "—";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleString();
}

function resultStatus(result: string): StatusBadgeStatus {
  switch (result) {
    case "success":
      return "ok";
    case "failed":
      return "error";
    case "running":
    case "stopping":
    case "stop_unconfirmed":
      // In-flight states (active or awaiting stop confirmation) —
      // never rendered as success or as a terminal failure.
      return "warning";
    default:
      // stopped / unknown / anything unrecognized stays neutral — never
      // presented as success.
      return "neutral";
  }
}

/** Human labels for `scripts stop` outcome actions (schema v2). */
const STOP_ACTION_LABELS: Record<string, string> = {
  stopped: "stopped",
  already_finished: "already finished",
  pane_gone: "pane already gone",
  stale_pane: "stale pane — not owned, untouched",
  stop_unconfirmed: "stop unconfirmed",
};

function stopActionLabel(action: string): string {
  return STOP_ACTION_LABELS[action] ?? action;
}

const SCRIPT_SOURCE_LABELS: Record<string, string> = {
  override: "override",
  "env-default": "env default",
  "t3.json": "t3.json",
  builtin: "builtin",
};

/**
 * `shell_source` labels for run records (#67). `host_default` is the
 * plugin's conservative host-OS fallback when detection was
 * inconclusive — shown as an auto-detected default, never as a user
 * choice (`flag` is the only user-selected source).
 */
const SHELL_SOURCE_LABELS: Record<string, string> = {
  flag: "explicit (--shell)",
  process_info: "detected from pane",
  host_default: "host default (auto-detected)",
};

/** Inert auto-trigger flags: listed as metadata, never as live triggers. */
function AutoFlags({ script }: { script: ProjectScript }) {
  const flags: string[] = [];
  if (script.runOnWorktreeCreate) flags.push("worktree create");
  if (script.runOnSettle) flags.push("settle");
  if (script.stopOnSettle) flags.push("stop on settle");
  if (script.asyncRun) flags.push("async");
  if (flags.length === 0) return null;
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <span className="text-xs text-muted-foreground">
            Auto: {flags.join(", ")} · not wired
          </span>
        }
      />
      <TooltipPopup side="bottom" className="max-w-72">
        Declared in the script definition, but upstream has no execution
        mapping for auto triggers yet (hoxay-plugins#60). Listed as inert
        metadata only.
      </TooltipPopup>
    </Tooltip>
  );
}

/** Capability gate states shared by the panes (T3 unavailable idiom). */
function CapabilityMessage({
  cap,
  supported,
  command,
}: {
  cap: ProjectsCapability | null | undefined;
  supported: boolean | null;
  command?: string;
}) {
  if (cap === null) {
    return (
      <SurfaceGroup>
        <SurfaceRow
          title="Projects plugin unavailable"
          description="Install or enable rebuildup.projects on this host and reopen."
        />
      </SurfaceGroup>
    );
  }
  if (supported === null) {
    return (
      <SurfaceGroup>
        <SurfaceLoadingRow>Checking plugin capabilities…</SurfaceLoadingRow>
      </SurfaceGroup>
    );
  }
  if (supported === false) {
    return (
      <SurfaceGroup>
        <SurfaceRow
          title={UNSUPPORTED_TEXT}
          description={command !== undefined ? `(${command})` : undefined}
        />
      </SurfaceGroup>
    );
  }
  return null;
}


/* ------------------------------ view slots ----------------------------- */

/** Data slots the surface view renders; the container fetches them in the
 * product shell and the story fixture injects them as props (issue #939). */
interface ProjectsSlot {
  result: ProjectsListResult | null;
  loading: boolean;
  error: string | null;
}

interface ScriptsSlot {
  result: ProjectScriptsListResult | null;
  loading: boolean;
  error: string | null;
}

interface RunsSlot {
  runs: ScriptRun[] | null;
  loading: boolean;
  error: string | null;
}

interface RunLogsSlot {
  result: ScriptLogsResult | null;
  loading: boolean;
  error: string | null;
}

/* ------------------------------ left column ----------------------------- */

function ScriptsPane({
  cap,
  project,
  repoRoot,
  shell,
  scripts,
  busyName,
  onRepoChange,
  onShellChange,
  onRun,
}: {
  cap: ProjectsCapability | null | undefined;
  project: ProjectSummary;
  repoRoot: string | null;
  shell: ProjectScriptShell;
  scripts: ScriptsSlot;
  busyName: string | null;
  onRepoChange?: ((root: string) => void) | undefined;
  onShellChange?: ((shell: ProjectScriptShell) => void) | undefined;
  onRun?: ((script: ProjectScript) => void) | undefined;
}) {
  const supported = supports(cap, "scripts");
  const canRun = supportsMutation(cap, "scripts run");
  const { result, loading, error } = scripts;

  if (cap === null || supported === null || supported === false) {
    return <CapabilityMessage cap={cap} supported={supported} command="scripts" />;
  }

  return (
    <div className="flex min-w-0 flex-col gap-3">
      <div className="flex min-w-0 items-center gap-2">
        <div className="min-w-0 flex-1">
          <div className="truncate text-sm font-medium text-foreground">
            {project.title}
          </div>
          <div className="truncate font-mono text-xs text-muted-foreground">
            {project.id}
          </div>
        </div>
        {project.pinned ? <StatusBadge size="sm" status="neutral">Pinned</StatusBadge> : null}
      </div>

      {project.repos.length > 1 ? (
        <label className="flex flex-col gap-1 text-xs text-muted-foreground">
          Repo
          <Select
            value={repoRoot ?? project.repos[0]?.root ?? ""}
            onValueChange={(value) => onRepoChange?.(value)}
          >
            <SelectTrigger aria-label="Project repo">
              <SelectValue>{repoRoot ?? project.repos[0]?.root ?? ""}</SelectValue>
            </SelectTrigger>
            <SelectContent>
              {project.repos.map((repo) => (
                <SelectItem key={repo.root} value={repo.root}>
                  {repo.root}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </label>
      ) : project.repos.length === 1 ? (
        <Tooltip>
          <TooltipTrigger
            render={
              <div className="truncate font-mono text-xs text-muted-foreground" />
            }
          >
            {project.repos[0]?.root}
          </TooltipTrigger>
          <TooltipPopup side="bottom" className="max-w-96 break-all">
            {project.repos[0]?.root}
          </TooltipPopup>
        </Tooltip>
      ) : null}

      {canRun === true ? (
        <label className="flex flex-col gap-1 text-xs text-muted-foreground">
          Shell
          <Select
            value={shell}
            onValueChange={(value) => onShellChange?.(value as ProjectScriptShell)}
          >
            <SelectTrigger aria-label="Script shell">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="auto">Auto (detect)</SelectItem>
              <SelectItem value="sh">sh</SelectItem>
              <SelectItem value="cmd">cmd</SelectItem>
              <SelectItem value="powershell">powershell</SelectItem>
            </SelectContent>
          </Select>
        </label>
      ) : null}

      {project.repos.length === 0 ? (
        <SurfaceGroup>
          <SurfaceRow title="This project has no repos" />
        </SurfaceGroup>
      ) : loading && result === null ? (
        <SurfaceSkeletonRows />
      ) : error !== null ? (
        <SurfaceGroup>
          <SurfaceRow title="Scripts unavailable" description={error} />
        </SurfaceGroup>
      ) : result !== null && result.scripts.length === 0 ? (
        <SurfaceGroup>
          <SurfaceRow
            title="No scripts resolved"
            description="The plugin resolved no scripts for this project/repo."
          />
        </SurfaceGroup>
      ) : (
        <SurfaceGroup>
          {result?.scripts.map((script) => {
            const busy = busyName === script.name;
            return (
              <SurfaceRow
                key={`${script.source}:${script.id}`}
                className="flex items-start gap-2"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-1.5">
                    <span className="truncate text-sm font-medium text-foreground">
                      {script.name}
                    </span>
                    {script.source !== "" ? (
                      <span className="text-2xs text-muted-foreground">
                        {SCRIPT_SOURCE_LABELS[script.source] ?? script.source}
                      </span>
                    ) : null}
                  </div>
                  <div className="truncate font-mono text-xs text-muted-foreground">
                    {script.command}
                  </div>
                  <AutoFlags script={script} />
                </div>
                {canRun === true ? (
                  <Button
                    size="xs"
                    variant="secondary"
                    disabled={busy || project.repos.length === 0}
                    onClick={() => onRun?.(script)}
                  >
                    {busy ? "Running…" : "Run"}
                  </Button>
                ) : null}
              </SurfaceRow>
            );
          })}
        </SurfaceGroup>
      )}

      {canRun === false ? (
        <SurfaceGroup>
          <SurfaceRow title={UNSUPPORTED_TEXT} description="(scripts run)" />
        </SurfaceGroup>
      ) : null}
    </div>
  );
}

/* ------------------------------ right column ---------------------------- */

function RunDetail({
  run,
  canStop,
  busy,
  logs,
  onStop,
}: {
  run: ScriptRun;
  canStop: boolean;
  busy: boolean;
  logs: RunLogsSlot;
  onStop?: ((runId: string) => void) | undefined;
}) {
  const { result: logsResult, loading: logsLoading, error: logsError } = logs;

  return (
    <SurfaceGroup divided={false} className="flex flex-col gap-3 p-3">
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-mono text-xs">{run.run_id}</span>
        <StatusBadge size="sm" status={resultStatus(run.result)}>{run.result}</StatusBadge>
        {run.exit_code !== null ? (
          <span className="text-xs text-muted-foreground tabular-nums">
            exit {run.exit_code}
          </span>
        ) : null}
        {isActiveScriptRunResult(run.result) && canStop ? (
          <Button
            size="xs"
            variant="secondary"
            disabled={busy}
            onClick={() => onStop?.(run.run_id)}
          >
            Stop
          </Button>
        ) : null}
      </div>
      {run.result === "stopping" || run.result === "stop_unconfirmed" ? (
        <p className="text-xs text-muted-foreground">
          {run.result === "stopping"
            ? "Stop requested — awaiting exit confirmation"
            : "Stop requested but exit could not be confirmed — still reconciling"}
          {run.stop_requested_at !== null
            ? ` (since ${formatTime(run.stop_requested_at)})`
            : ""}
        </p>
      ) : null}
      <dl className="flex flex-col gap-1 text-xs">
        <div className="flex gap-2">
          <dt className="w-16 shrink-0 text-muted-foreground">Script</dt>
          <dd className="min-w-0 flex-1 truncate">
            {run.script?.name ?? run.script?.id ?? "—"}
          </dd>
        </div>
        <div className="flex gap-2">
          <dt className="w-16 shrink-0 text-muted-foreground">Repo</dt>
          <dd className="min-w-0 flex-1 truncate font-mono">
            {run.repo?.root ?? run.cwd ?? "—"}
          </dd>
        </div>
        <div className="flex gap-2">
          <dt className="w-16 shrink-0 text-muted-foreground">Started</dt>
          <dd className="min-w-0 flex-1">{formatTime(run.started_at)}</dd>
        </div>
        <div className="flex gap-2">
          <dt className="w-16 shrink-0 text-muted-foreground">Finished</dt>
          <dd className="min-w-0 flex-1">{formatTime(run.finished_at)}</dd>
        </div>
        {run.stop_requested_at !== null ? (
          <div className="flex gap-2">
            <dt className="w-16 shrink-0 text-muted-foreground">Stop req.</dt>
            <dd className="min-w-0 flex-1">{formatTime(run.stop_requested_at)}</dd>
          </div>
        ) : null}
        {run.shell_family !== null ? (
          <div className="flex gap-2">
            <dt className="w-16 shrink-0 text-muted-foreground">Shell</dt>
            <dd className="min-w-0 flex-1">
              {run.shell_family}
              {run.shell_source !== null
                ? ` · ${SHELL_SOURCE_LABELS[run.shell_source] ?? run.shell_source}`
                : ""}
            </dd>
          </div>
        ) : null}
        {run.host !== null || run.session_key !== null ? (
          <div className="flex gap-2">
            <dt className="w-16 shrink-0 text-muted-foreground">Host</dt>
            <dd className="min-w-0 flex-1 truncate font-mono">
              {run.host ?? "—"}
              {run.session_key !== null ? ` · ${run.session_key}` : ""}
            </dd>
          </div>
        ) : null}
        {run.error !== null ? (
          <div className="flex gap-2">
            <dt className="w-16 shrink-0 text-muted-foreground">Error</dt>
            <dd className="min-w-0 flex-1 text-destructive">{run.error}</dd>
          </div>
        ) : null}
      </dl>
      {run.command_line !== null ? (
        <pre className="max-h-24 overflow-auto rounded-md border border-border bg-muted/40 p-2 font-mono text-xs whitespace-pre-wrap break-all">
          {run.command_line}
        </pre>
      ) : null}
      <div className="text-xs font-medium text-muted-foreground">Log</div>
      {logsLoading ? (
        <p className="text-xs text-muted-foreground" role="status">
          Loading log…
        </p>
      ) : logsError !== null ? (
        <p className="text-xs text-destructive">Log unavailable: {logsError}</p>
      ) : logsResult !== null && logsResult.log !== null && logsResult.log !== "" ? (
        <pre className="max-h-48 overflow-auto rounded-md border border-border bg-muted/40 p-2 font-mono text-xs whitespace-pre-wrap break-all">
          {logsResult.log}
        </pre>
      ) : (
        <p className="text-xs text-muted-foreground">No log captured for this run</p>
      )}
    </SurfaceGroup>
  );
}

function RunsPane({
  cap,
  runs,
  selectedRunId,
  logs,
  busy,
  onSelectRun,
  onStop,
  onRefresh,
}: {
  cap: ProjectsCapability | null | undefined;
  runs: RunsSlot;
  selectedRunId: string | null;
  logs: RunLogsSlot;
  busy: boolean;
  onSelectRun?: ((runId: string | null) => void) | undefined;
  onStop?: ((runId: string) => void) | undefined;
  onRefresh?: (() => void) | undefined;
}) {
  const canStop = supportsMutation(cap, "scripts stop");
  const supported = supports(cap, "scripts");
  const { runs: runList, loading, error } = runs;
  const selectedRun = useMemo(
    () => runList?.find((r) => r.run_id === selectedRunId) ?? null,
    [runList, selectedRunId],
  );

  if (cap === null || supported === null || supported === false) {
    return (
      <SurfaceSection title="Runs">
        <CapabilityMessage cap={cap} supported={supported} command="scripts" />
      </SurfaceSection>
    );
  }
  if (loading && runList === null) {
    return (
      <SurfaceSection title="Runs">
        <SurfaceSkeletonRows />
      </SurfaceSection>
    );
  }
  if (error !== null) {
    return (
      <SurfaceSection title="Runs">
        <SurfaceGroup>
          <SurfaceRow title="Runs unavailable" description={error} />
        </SurfaceGroup>
      </SurfaceSection>
    );
  }

  return (
    <SurfaceSection
      title="Runs"
      action={
        <Button
          size="icon-xs"
          variant="ghost"
          aria-label="Refresh runs"
          onClick={() => onRefresh?.()}
          disabled={loading}
        >
          <RefreshIcon refreshing={loading} />
        </Button>
      }
    >
      {runList !== null && runList.length === 0 ? (
        <SurfaceGroup>
          <SurfaceRow title="No script runs recorded" />
        </SurfaceGroup>
      ) : (
        <SurfaceGroup>
          {runList?.map((run) => {
            const selected = run.run_id === selectedRunId;
            return (
              // oxlint-disable-next-line herdr-t3/no-raw-control -- composite run row (selection + badges), same pattern as GitSurface file rows
              <button
                key={run.run_id}
                type="button"
                onClick={() => onSelectRun?.(selected ? null : run.run_id)}
                className={`flex w-full items-center gap-2 px-3 py-2.5 text-left outline-none transition-colors hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring sm:px-4 ${
                  selected ? "bg-accent" : ""
                }`}
              >
                <StatusBadge size="sm" status={resultStatus(run.result)}>
                  {run.result}
                </StatusBadge>
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-sm text-foreground">
                    {run.script?.name ?? run.script?.id ?? run.run_id}
                  </span>
                  <span className="block truncate font-mono text-xs text-muted-foreground">
                    {run.repo?.root ?? run.cwd ?? run.run_id} ·{" "}
                    {formatTime(run.started_at)}
                  </span>
                </span>
                {run.exit_code !== null ? (
                  <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                    exit {run.exit_code}
                  </span>
                ) : null}
              </button>
            );
          })}
        </SurfaceGroup>
      )}
      {canStop === false ? (
        <SurfaceGroup>
          <SurfaceRow title={UNSUPPORTED_TEXT} description="(scripts stop)" />
        </SurfaceGroup>
      ) : null}
      {selectedRun !== null ? (
        <RunDetail
          run={selectedRun}
          canStop={canStop === true}
          busy={busy}
          logs={logs}
          onStop={onStop}
        />
      ) : null}
    </SurfaceSection>
  );
}

/* --------------------------------- view --------------------------------- */

export interface ProjectScriptsSurfaceViewProps {
  cap: ProjectsCapability | null | undefined;
  projects: ProjectsSlot;
  selectedProjectId: string | null;
  repoRoot: string | null;
  shell: ProjectScriptShell;
  scripts: ScriptsSlot;
  busyName: string | null;
  runs: RunsSlot;
  selectedRunId: string | null;
  runLogs: RunLogsSlot;
  stopBusy: boolean;
  onProjectSelect?: ((id: string) => void) | undefined;
  onRepoChange?: ((root: string) => void) | undefined;
  onShellChange?: ((shell: ProjectScriptShell) => void) | undefined;
  onRunScript?: ((script: ProjectScript) => void) | undefined;
  onSelectRun?: ((runId: string | null) => void) | undefined;
  onStopRun?: ((runId: string) => void) | undefined;
  onRefreshProjects?: (() => void) | undefined;
  onRefreshRuns?: (() => void) | undefined;
}

/** Prop-driven render of the whole surface; all fetch/mutation wiring
 * lives in `ProjectScriptsSurface` (product) or the fixture. */
export function ProjectScriptsSurfaceView({
  cap,
  projects,
  selectedProjectId,
  repoRoot,
  shell,
  scripts,
  busyName,
  runs,
  selectedRunId,
  runLogs,
  stopBusy,
  onProjectSelect,
  onRepoChange,
  onShellChange,
  onRunScript,
  onSelectRun,
  onStopRun,
  onRefreshProjects,
  onRefreshRuns,
}: ProjectScriptsSurfaceViewProps) {
  const projectsSupported = supports(cap, "list");
  const selectedProject = useMemo(
    () =>
      projects.result?.projects.find((p) => p.id === selectedProjectId) ??
      null,
    [projects.result, selectedProjectId],
  );
  const { result: projectsResult, loading: projectsLoading, error: projectsError } =
    projects;

  return (
    <div className="flex h-full min-h-0 flex-col">
      <DialogPanel scrollAreaClassName="min-h-0 flex-1">
        <p className="text-sm text-muted-foreground">
          Project-defined scripts from the rebuildup.projects plugin. Runs
          execute in dedicated herdr workspaces; results and logs are
          reported as the plugin records them.
        </p>
        {cap === null ? (
          <CapabilityMessage cap={cap} supported={projectsSupported} command="list" />
        ) : cap === undefined ? (
          <SurfaceGroup>
            <SurfaceLoadingRow>Checking plugin capabilities…</SurfaceLoadingRow>
          </SurfaceGroup>
        ) : (
          <>
            <div className="grid gap-4 sm:grid-cols-2">
              <SurfaceSection
                title="Projects"
                action={
                  <Button
                    size="icon-xs"
                    variant="ghost"
                    aria-label="Refresh projects"
                    onClick={() => onRefreshProjects?.()}
                    disabled={projectsLoading}
                  >
                    <RefreshIcon refreshing={projectsLoading} />
                  </Button>
                }
              >
                {projectsSupported === null ? (
                  <SurfaceSkeletonRows />
                ) : projectsSupported === false ? (
                  <SurfaceGroup>
                    <SurfaceRow
                      title={UNSUPPORTED_TEXT}
                      description="(list)"
                    />
                  </SurfaceGroup>
                ) : projectsLoading && projectsResult === null ? (
                  <SurfaceSkeletonRows />
                ) : projectsError !== null ? (
                  <SurfaceGroup>
                    <SurfaceRow
                      title="Projects unavailable"
                      description={projectsError}
                    />
                  </SurfaceGroup>
                ) : projectsResult !== null && projectsResult.projects.length === 0 ? (
                  <SurfaceGroup>
                    <SurfaceRow
                      title="No projects registered"
                      description="Register a repo below or discover repos from session panes."
                    />
                  </SurfaceGroup>
                ) : (
                  <SurfaceGroup>
                    {projectsResult?.projects.map((project) => {
                      const selected = project.id === selectedProjectId;
                      return (
                        // oxlint-disable-next-line herdr-t3/no-raw-control -- composite picker row (selection + metadata), same pattern as GitSurface file rows
                        <button
                          key={project.id}
                          type="button"
                          onClick={() => onProjectSelect?.(project.id)}
                          className={`flex w-full items-center gap-2 px-3 py-2.5 text-left outline-none transition-colors hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring sm:px-4 ${
                            selected ? "bg-accent" : ""
                          }`}
                        >
                          <span className="min-w-0 flex-1">
                            <span className="block truncate text-sm font-medium text-foreground">
                              {project.title}
                            </span>
                            <span className="block truncate font-mono text-xs text-muted-foreground">
                              {project.id} · {project.repos.length} repo
                              {project.repos.length === 1 ? "" : "s"}
                            </span>
                          </span>
                          {project.pinned ? (
                            <StatusBadge size="sm" status="neutral">Pinned</StatusBadge>
                          ) : null}
                        </button>
                      );
                    })}
                  </SurfaceGroup>
                )}
              </SurfaceSection>

              <div className="min-w-0 border-border max-sm:border-t max-sm:pt-4 sm:border-l sm:pl-4">
                {selectedProject !== null ? (
                  <ScriptsPane
                    cap={cap}
                    project={selectedProject}
                    repoRoot={repoRoot}
                    shell={shell}
                    scripts={scripts}
                    busyName={busyName}
                    onRepoChange={onRepoChange}
                    onShellChange={onShellChange}
                    onRun={onRunScript}
                  />
                ) : projectsResult !== null && projectsResult.projects.length === 0 ? (
                  <SurfaceGroup>
                    <SurfaceRow title="No projects registered" />
                  </SurfaceGroup>
                ) : (
                  <SurfaceGroup>
                    <SurfaceRow title="Select a project to list its scripts" />
                  </SurfaceGroup>
                )}
              </div>
            </div>

            <RunsPane
              cap={cap}
              runs={runs}
              selectedRunId={selectedRunId}
              logs={runLogs}
              busy={stopBusy}
              onSelectRun={onSelectRun}
              onStop={onStopRun}
              onRefresh={onRefreshRuns}
            />
          </>
        )}
      </DialogPanel>
    </div>
  );
}

/* ------------------------------ surface --------------------------------- */

/** Issue #333: docked right-panel surface (was ProjectScriptsDialog). */
export function ProjectScriptsSurface({
  machine,
}: {
  machine: string;
}) {
  const [cap, setCap] = useState<ProjectsCapability | null | undefined>(undefined);
  const [projectsResult, setProjectsResult] = useState<ProjectsListResult | null>(null);
  const [projectsLoading, setProjectsLoading] = useState(false);
  const [projectsError, setProjectsError] = useState<string | null>(null);
  const [selectedProjectId, setSelectedProjectId] = useState<string | null>(null);
  const [repoRoot, setRepoRoot] = useState<string | null>(null);
  const [runs, setRuns] = useState<ScriptRun[] | null>(null);
  const [runsLoading, setRunsLoading] = useState(false);
  const [runsError, setRunsError] = useState<string | null>(null);
  const [selectedRunId, setSelectedRunId] = useState<string | null>(null);
  const [refreshKey, setRefreshKey] = useState(0);
  const [stopBusy, setStopBusy] = useState(false);
  const [scriptsResult, setScriptsResult] = useState<ProjectScriptsListResult | null>(null);
  const [scriptsLoading, setScriptsLoading] = useState(false);
  const [scriptsError, setScriptsError] = useState<string | null>(null);
  const [busyName, setBusyName] = useState<string | null>(null);
  const [shell, setShell] = useState<ProjectScriptShell>("auto");
  const [runLogs, setRunLogs] = useState<ScriptLogsResult | null>(null);
  const [runLogsLoading, setRunLogsLoading] = useState(false);
  const [runLogsError, setRunLogsError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    projectScriptsCapability(machine).then((next) => {
      if (!cancelled) setCap(next);
    });
    return () => {
      cancelled = true;
    };
  }, [machine]);

  const loadProjects = useCallback(() => {
    setProjectsLoading(true);
    setProjectsError(null);
    fetchProjectsList(machine)
      .then((result) => {
        setProjectsResult(result);
        setSelectedProjectId((prev) =>
          prev !== null && result.projects.some((p) => p.id === prev)
            ? prev
            : (result.projects[0]?.id ?? null),
        );
      })
      .catch((err: unknown) => {
        setProjectsResult(null);
        setProjectsError(projectsErrorText(err));
      })
      .finally(() => setProjectsLoading(false));
  }, [machine]);

  const loadRuns = useCallback(() => {
    setRunsLoading(true);
    setRunsError(null);
    fetchScriptResults(machine)
      .then((result) => setRuns(result.runs))
      .catch((err: unknown) => {
        setRuns(null);
        setRunsError(projectsErrorText(err));
      })
      .finally(() => setRunsLoading(false));
  }, [machine]);

  const projectsSupported = supports(cap, "list");
  const scriptsSupported = supports(cap, "scripts");

  useEffect(() => {
    if (projectsSupported === true) loadProjects();
  }, [projectsSupported, loadProjects]);

  useEffect(() => {
    if (scriptsSupported === true) loadRuns();
  }, [scriptsSupported, loadRuns, refreshKey]);

  const selectedProject = useMemo(
    () => projectsResult?.projects.find((p) => p.id === selectedProjectId) ?? null,
    [projectsResult, selectedProjectId],
  );

  // `--repo` is only sent for multi-repo projects (see ScriptsPane notes).
  const multiRepo = (selectedProject?.repos.length ?? 0) > 1;
  const effectiveRepo = multiRepo ? repoRoot : null;

  // Scripts list for the selected project — was ScriptsPane's own fetch;
  // lifted so the fixture can inject the slot (issue #939). Clearing on
  // project/repo change mirrors the old keyed remount + load().
  useEffect(() => {
    setScriptsResult(null);
    setScriptsError(null);
    if (selectedProject === null || scriptsSupported !== true) {
      setScriptsLoading(false);
      return;
    }
    let cancelled = false;
    setScriptsLoading(true);
    fetchProjectScriptsList(machine, selectedProject.id, {
      repo: effectiveRepo ?? undefined,
    })
      .then((result) => {
        if (!cancelled) setScriptsResult(result);
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setScriptsResult(null);
          setScriptsError(projectsErrorText(err));
        }
      })
      .finally(() => {
        if (!cancelled) setScriptsLoading(false);
      });
    return () => {
      cancelled = true;
    };
    // effectiveRepo is the stable selection; project.id/machine scope it.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [machine, selectedProject?.id, effectiveRepo, scriptsSupported, refreshKey]);

  // Run logs for the selected run — was RunDetail's own fetch.
  const selectedRun = useMemo(
    () => runs?.find((r) => r.run_id === selectedRunId) ?? null,
    [runs, selectedRunId],
  );
  const detailRunId = selectedRun?.run_id ?? null;
  useEffect(() => {
    setRunLogs(null);
    setRunLogsError(null);
    if (detailRunId === null) {
      setRunLogsLoading(false);
      return;
    }
    let cancelled = false;
    setRunLogsLoading(true);
    fetchScriptLogs(machine, detailRunId)
      .then((result) => {
        if (!cancelled) setRunLogs(result);
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setRunLogs(null);
          setRunLogsError(projectsErrorText(err));
        }
      })
      .finally(() => {
        if (!cancelled) setRunLogsLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [machine, detailRunId]);

  // Reset the repo pick whenever the project changes; default to the
  // first member root so multi-repo runs never go out without --repo.
  // Also resets the scripts slot + shell/busy state the old keyed
  // ScriptsPane remount used to drop.
  useEffect(() => {
    setRepoRoot(selectedProject?.repos[0]?.root ?? null);
    setSelectedRunId(null);
    setScriptsResult(null);
    setScriptsError(null);
    setScriptsLoading(false);
    setBusyName(null);
    setShell("auto");
  }, [selectedProject?.id]); // eslint-disable-line react-hooks/exhaustive-deps -- reset repo/run/scripts selection only when the project identity changes

  const refreshAll = useCallback(() => {
    setRefreshKey((k) => k + 1);
    loadProjects();
    loadRuns();
  }, [loadProjects, loadRuns]);

  const runScript = useCallback(
    async (script: ProjectScript) => {
      if (selectedProject === null) return;
      setBusyName(script.name);
      try {
        const { run: started } = await runProjectScript(machine, selectedProject.id, script.name, {
          repo: effectiveRepo ?? undefined,
          shell,
        });
        // Display the record exactly as returned — `running` does not mean
        // the process is alive and is never upgraded to `success`.
        pushNotice({
          kind: "info",
          title: `Started "${started.script?.name ?? script.name}"`,
          body: started.result,
        });
        setRefreshKey((k) => k + 1);
        loadRuns();
      } catch (err: unknown) {
        let text = projectsErrorText(err);
        const classified = classifyProjectScriptsError(err);
        if (classified.kind === "plugin" && classified.code === "repo_ambiguous") {
          // Issue #257: the contract error carries `repos` itself; only fall
          // back to the project list's registered members when the plugin
          // revision predates error fields.
          const candidates = repoAmbiguousRepoRoots(err) ?? selectedProject.repos.map((r) => r.root);
          if (candidates.length > 0) text += ` — candidates: ${candidates.join(", ")}`;
        }
        pushNotice({ kind: "error", title: "Could not run script", body: text });
      } finally {
        setBusyName(null);
      }
    },
    [machine, selectedProject, effectiveRepo, shell, loadRuns],
  );

  const stopRun = useCallback(
    async (runId: string) => {
      setStopBusy(true);
      try {
        const result = await stopProjectScripts(machine, runId);
        const summary = result.outcomes
          .map((o: ScriptRunOutcome) => `${o.run.run_id}: ${stopActionLabel(o.action)}`)
          .join(", ");
        pushNotice({
          kind: "info",
          title: "Stop requested",
          body: summary === "" ? undefined : summary,
        });
        loadRuns();
      } catch (err: unknown) {
        pushNotice({
          kind: "error",
          title: "Could not stop script run",
          body: projectsErrorText(err),
        });
      } finally {
        setStopBusy(false);
      }
    },
    [machine, loadRuns],
  );

  return (
    <ProjectScriptsSurfaceView
      cap={cap}
      projects={{
        result: projectsResult,
        loading: projectsLoading,
        error: projectsError,
      }}
      selectedProjectId={selectedProjectId}
      repoRoot={repoRoot}
      shell={shell}
      scripts={{
        result: scriptsResult,
        loading: scriptsLoading,
        error: scriptsError,
      }}
      busyName={busyName}
      runs={{ runs, loading: runsLoading, error: runsError }}
      selectedRunId={selectedRunId}
      runLogs={{
        result: runLogs,
        loading: runLogsLoading,
        error: runLogsError,
      }}
      stopBusy={stopBusy}
      onProjectSelect={setSelectedProjectId}
      onRepoChange={setRepoRoot}
      onShellChange={setShell}
      onRunScript={(script) => void runScript(script)}
      onSelectRun={setSelectedRunId}
      onStopRun={(runId) => void stopRun(runId)}
      onRefreshProjects={loadProjects}
      onRefreshRuns={refreshAll}
    />
  );
}

/* -------------------------------- fixture ------------------------------- */

/**
 * Story fixture (issue #939): mounts the real
 * `ProjectScriptsSurfaceView` with prop-driven data slots. Selection,
 * repo pick and shell keep local toggle state so disclosure
 * interactions stay honest; every fetch/mutation is bypassed.
 * `cap.commands`/`cap.mutationCommands` arrive as JSON arrays and are
 * normalized to Sets; an absent `cap` key leaves the capability probe
 * pending (`undefined` → "Checking plugin capabilities…").
 */
export interface ProjectScriptsSurfaceFixtureProps {
  machine?: string;
  cap?:
    | (Omit<ProjectsCapability, "commands" | "mutationCommands"> & {
        commands?: Iterable<string> | ReadonlySet<string>;
        mutationCommands?: Iterable<string> | ReadonlySet<string>;
      })
    | null;
  projects?: Partial<ProjectsSlot>;
  /** Absent → auto-select the first project (product default); `null` →
   * none selected; a string pins the selection. */
  selectedProjectId?: string | null;
  repoRoot?: string | null;
  shell?: ProjectScriptShell;
  scripts?: Partial<ScriptsSlot> & { busyName?: string | null };
  runs?: Partial<RunsSlot>;
  selectedRunId?: string | null;
  runLogs?: Partial<RunLogsSlot>;
  stopBusy?: boolean;
}

export function ProjectScriptsSurfaceFixture(
  props: ProjectScriptsSurfaceFixtureProps,
) {
  const projectsSlot: ProjectsSlot = {
    result: props.projects?.result ?? null,
    loading: props.projects?.loading ?? false,
    error: props.projects?.error ?? null,
  };
  const [selectedProjectId, setSelectedProjectId] = useState<string | null>(() => {
    if (props.selectedProjectId !== undefined) return props.selectedProjectId;
    return projectsSlot.result?.projects[0]?.id ?? null;
  });
  const selectedProject =
    projectsSlot.result?.projects.find((p) => p.id === selectedProjectId) ?? null;
  const [repoRoot, setRepoRoot] = useState<string | null>(() => {
    if (props.repoRoot !== undefined) return props.repoRoot;
    return selectedProject?.repos[0]?.root ?? null;
  });
  const [shell, setShell] = useState<ProjectScriptShell>(() => props.shell ?? "auto");
  const [selectedRunId, setSelectedRunId] = useState<string | null>(
    () => props.selectedRunId ?? null,
  );
  // Mirror the product container's project-change reset (repo pick
  // defaults to the first member root; run selection and shell clear).
  const prevProjectId = useRef(selectedProjectId);
  useEffect(() => {
    if (prevProjectId.current === selectedProjectId) return;
    prevProjectId.current = selectedProjectId;
    const next =
      projectsSlot.result?.projects.find((p) => p.id === selectedProjectId) ??
      null;
    setRepoRoot(next?.repos[0]?.root ?? null);
    setSelectedRunId(null);
    setShell("auto");
    // eslint-disable-next-line react-hooks/exhaustive-deps -- project-identity reset only
  }, [selectedProjectId]);
  const cap =
    props.cap === undefined || props.cap === null
      ? props.cap
      : ({
          ...props.cap,
          commands: new Set(props.cap.commands ?? []),
          mutationCommands: new Set(props.cap.mutationCommands ?? []),
        } as ProjectsCapability);
  return (
    <ProjectScriptsSurfaceView
      cap={cap}
      projects={projectsSlot}
      selectedProjectId={selectedProjectId}
      repoRoot={repoRoot}
      shell={shell}
      scripts={{
        result: props.scripts?.result ?? null,
        loading: props.scripts?.loading ?? false,
        error: props.scripts?.error ?? null,
      }}
      busyName={props.scripts?.busyName ?? null}
      runs={{
        runs: props.runs?.runs ?? null,
        loading: props.runs?.loading ?? false,
        error: props.runs?.error ?? null,
      }}
      selectedRunId={selectedRunId}
      runLogs={{
        result: props.runLogs?.result ?? null,
        loading: props.runLogs?.loading ?? false,
        error: props.runLogs?.error ?? null,
      }}
      stopBusy={props.stopBusy ?? false}
      onProjectSelect={setSelectedProjectId}
      onRepoChange={setRepoRoot}
      onShellChange={setShell}
      onSelectRun={setSelectedRunId}
    />
  );
}
