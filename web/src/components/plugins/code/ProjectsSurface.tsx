/*
 * Projects surface (issue #252, ADR-0011/ADR-0014): the host's
 * `rebuildup.projects` plugin (`herdr-plugins.projects/v1` pinned at
 * rebuildup/hoxay-plugins@2dcb2abf) owns the project registry —
 * list/show/discover/register/update/flag setters, settings
 * get/set/unset, and repos list/add/remove. Registry state is
 * host-global, so this surface is machine-scoped, not pane-scoped.
 *
 * Every control is gated on the host's advertised `capability.commands`
 * (reads) and `mutation_commands` (writes, entries may carry the
 * subcommand — "settings set", "repos add", …). The `scripts *`
 * commands belong to issue #253 and are intentionally absent here.
 *
 * Composition follows the T3 Code settings idiom (issue #410,
 * docs/design/ux/conformance-audit.md; cf. ProjectSettingsPanel +
 * settingsLayout): `SurfaceSection` titles, `SurfaceGroup`/`SurfaceRow`
 * rows, `Skeleton` loading rows, row-level title/description empty and
 * error states, and transient mutation feedback through the shared
 * toast store (`pushNotice`).
 */
import { useCallback, useEffect, useState } from "react";
import type { ReactNode } from "react";
import { FolderSearchIcon, RefreshCwIcon } from "lucide-react";

import { StatusBadge } from "../../ui/feedback/status-badge.tsx";
import { Button } from "../../ui/actions/button.tsx";
import { Input, Textarea } from "../../ui/fields/input.tsx";
import { Switch } from "../../ui/actions/switch.tsx";
import { DialogPanel } from "../../ui/overlays/dialog.tsx";
import {
  SurfaceGroup,
  SurfaceRow,
  SurfaceSection,
  SurfaceSkeletonRows,
} from "../surfaceLayout.tsx";
import { pushNotice } from "../../../shell/notifications/notices.ts";
import {
  addProjectRepos,
  classifyProjectsError,
  fetchProjectRepos,
  fetchProjectSettings,
  fetchProjectsDiscover,
  fetchProjectsList,
  projectsCapability,
  projectsSupports,
  projectsSupportsMutation,
  registerProject,
  removeProjectRepos,
  seedProjectsPluginCallForStory,
  setProjectFlag,
  setProjectSetting,
  unsetProjectSetting,
  updateProject,
  type ProjectsCapability,
  type ProjectsCallError,
  type ProjectsDiscoverResult,
  type ProjectsListResult,
  type Project,
  type ProjectReposResult,
  type ProjectSettingsResult,
} from "../../../shell/plugins/code/projects.ts";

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
  repo_already_registered: "repo already registered to a project",
  repo_not_found: "repo not found in project",
  invalid_project_id: "invalid project id",
  settings_key_not_allowed: "settings key not allowed",
  not_a_repo: "not a git repository",
  bare_repo: "bare repository (no work tree)",
  git_missing: "git not found on the host",
  timeout: "git command timed out",
  git_error: "git error",
  usage: "invalid arguments",
  plugin_error: "plugin error",
};

function pluginErrorLabel(code: string): string {
  return PLUGIN_ERROR_LABELS[code] ?? `plugin error (${code})`;
}

/** One-line classified reason for a failed projects call. */
function projectsErrorText(error: unknown): string {
  const classified: ProjectsCallError = classifyProjectsError(error);
  if (classified.kind === "unavailable") {
    return (
      UNAVAILABLE_LABELS[classified.reason] ??
      UNAVAILABLE_LABELS["error"] ??
      "projects unavailable"
    );
  }
  return `${pluginErrorLabel(classified.code)}${classified.detail ? ` — ${classified.detail}` : ""}`;
}

/** Shared busy state for one mutation control; feedback goes to toasts. */
function useProjectsMutation() {
  const [busy, setBusy] = useState(false);
  const run = useCallback(async (action: () => Promise<string | void>) => {
    setBusy(true);
    try {
      const note = await action();
      pushNotice({ kind: "info", title: note ?? "Done" });
    } catch (err: unknown) {
      pushNotice({ kind: "error", title: "Projects mutation failed", body: projectsErrorText(err) });
    } finally {
      setBusy(false);
    }
  }, []);
  return { busy, run };
}

/* ------------------------------ list ---------------------------------- */

function ProjectRow({
  project,
  selected,
  onSelect,
}: {
  project: Project;
  selected: boolean;
  onSelect: () => void;
}) {
  return (
    // oxlint-disable-next-line herdr-t3/no-raw-control -- composite selection row with badges, same pattern as GitSurface file rows
    <button
      type="button"
      onClick={onSelect}
      className={`flex w-full min-w-0 items-center gap-2 px-3 py-2.5 text-left outline-none transition-colors hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring sm:px-4 ${
        selected ? "bg-accent" : ""
      }`}
    >
      <span className="min-w-0 flex-1">
        <span className="block truncate text-sm font-medium text-foreground">
          {project.title}
        </span>
        <span className="block truncate font-mono text-xs text-muted-foreground">
          {project.id}
        </span>
      </span>
      {project.pinned ? <StatusBadge size="sm" status="info">Pinned</StatusBadge> : null}
      {project.archived ? <StatusBadge size="sm" status="neutral">Archived</StatusBadge> : null}
      <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
        {project.repos.length} repo{project.repos.length === 1 ? "" : "s"}
      </span>
    </button>
  );
}

/* ------------------------------ detail -------------------------------- */

export interface ProjectsDetailViewProps {
  cap: ProjectsCapability | null | undefined;
  project: Project;
  repos: ProjectReposResult | null;
  reposError: string | null;
  reposLoading: boolean;
  settings: ProjectSettingsResult | null;
  settingsError: string | null;
  settingsLoading: boolean;
  titleDraft: string;
  repoPaths: string;
  settingKey: string;
  settingValue: string;
  busy: boolean;
  onTitleDraftChange: (value: string) => void;
  onRepoPathsChange: (value: string) => void;
  onSettingKeyChange: (value: string) => void;
  onSettingValueChange: (value: string) => void;
  onRename: () => void;
  onFlag: (flag: "pin" | "unpin" | "archive" | "unarchive", label: string) => void;
  onAddRepos: () => void;
  onRemoveRepos: () => void;
  onSetSetting: () => void;
  onUnsetSetting: (key: string) => void;
}

export function ProjectsDetailView({
  cap,
  project,
  repos,
  reposError,
  reposLoading,
  settings,
  settingsError,
  settingsLoading,
  titleDraft,
  repoPaths,
  settingKey,
  settingValue,
  busy,
  onTitleDraftChange,
  onRepoPathsChange,
  onSettingKeyChange,
  onSettingValueChange,
  onRename,
  onFlag,
  onAddRepos,
  onRemoveRepos,
  onSetSetting,
  onUnsetSetting,
}: ProjectsDetailViewProps) {
  const reposSupported = projectsSupports(cap, "repos");
  const settingsSupported = projectsSupports(cap, "settings");
  const canUpdate = projectsSupportsMutation(cap, "update");
  const canFlag = (flag: string) => projectsSupportsMutation(cap, flag);
  const canReposMutation = (entry: string) => projectsSupportsMutation(cap, entry);
  const canSettingsMutation = (entry: string) => projectsSupportsMutation(cap, entry);

  const parsedRepoPaths = repoPaths
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line !== "");

  const flagButton = (flag: "pin" | "unpin" | "archive" | "unarchive", label: string) => {
    if (canFlag(flag) !== true) return null;
    return (
      <Button
        key={flag}
        size="xs"
        variant="secondary"
        disabled={busy}
        onClick={() => onFlag(flag, label)}
      >
        {label}
      </Button>
    );
  };

  return (
    <div className="flex flex-col gap-6">
      {/* Identity + flags */}
      <SurfaceGroup divided={false}>
        <SurfaceRow className="flex flex-wrap items-center gap-2">
          <span className="font-mono text-2xs text-muted-foreground">{project.id}</span>
          {project.pinned ? <StatusBadge size="sm" status="info">Pinned</StatusBadge> : null}
          {project.archived ? <StatusBadge size="sm" status="neutral">Archived</StatusBadge> : null}
          {flagButton(project.pinned ? "unpin" : "pin", project.pinned ? "Unpin" : "Pin")}
          {flagButton(
            project.archived ? "unarchive" : "archive",
            project.archived ? "Unarchive" : "Archive",
          )}
        </SurfaceRow>
      </SurfaceGroup>

      {/* Rename */}
      {canUpdate === true ? (
        <SurfaceSection title="Rename">
          <SurfaceGroup divided={false}>
            <SurfaceRow>
              <div className="flex flex-col gap-2 sm:flex-row sm:items-end">
                <label className="flex min-w-0 flex-1 flex-col gap-1 text-xs text-muted-foreground">
                  Title
                  <Input
                    value={titleDraft}
                    onChange={(e) => onTitleDraftChange(e.currentTarget.value)}
                    placeholder={project.title}
                  />
                </label>
                <Button
                  size="sm"
                  variant="secondary"
                  disabled={
                    busy ||
                    titleDraft.trim() === "" ||
                    titleDraft.trim() === project.title
                  }
                  onClick={onRename}
                >
                  Rename
                </Button>
              </div>
            </SurfaceRow>
          </SurfaceGroup>
        </SurfaceSection>
      ) : null}

      {/* Repos */}
      <SurfaceSection title="Repos">
        {reposSupported === null ? (
          <SurfaceSkeletonRows rows={2} />
        ) : reposSupported === false ? (
          <SurfaceGroup>
            <SurfaceRow title="Not supported by this plugin version" />
          </SurfaceGroup>
        ) : reposLoading && repos === null ? (
          <SurfaceSkeletonRows rows={2} />
        ) : reposError !== null ? (
          <SurfaceGroup>
            <SurfaceRow title="Repos unavailable" description={reposError} />
          </SurfaceGroup>
        ) : repos !== null ? (
          <>
            {repos.repos.length === 0 ? (
              <SurfaceGroup>
                <SurfaceRow title="No repos" />
              </SurfaceGroup>
            ) : (
              <SurfaceGroup>
                {repos.repos.map((repo) => (
                  <SurfaceRow key={repo.root} className="flex flex-col gap-0.5">
                    <div className="flex min-w-0 items-center gap-1.5">
                      <span className="min-w-0 flex-1 truncate font-mono text-sm text-foreground">
                        {repo.root}
                      </span>
                      {repo.dirty === true ? <StatusBadge size="sm" status="warning">Dirty</StatusBadge> : null}
                      {repo.has_submodules === true ? (
                        <span className="text-2xs text-muted-foreground">Submodules</span>
                      ) : null}
                    </div>
                    <p className="truncate text-xs text-muted-foreground">
                      {repo.branch ?? "branch unknown"}
                      {repo.remote ? ` · ${repo.remote}` : " · no remote"}
                      {/* #69 tri-state: null = probe failure/unknown, never
                          conflated with a probed `false`. */}
                      {repo.has_submodules === null ? " · submodules unknown" : ""}
                    </p>
                  </SurfaceRow>
                ))}
                {repos.skipped.map((entry) => (
                  <SurfaceRow key={entry.root}>
                    <p className="font-mono text-xs text-muted-foreground">
                      {entry.root} — skipped ({entry.reason})
                    </p>
                  </SurfaceRow>
                ))}
              </SurfaceGroup>
            )}
            {canReposMutation("repos add") === true ||
            canReposMutation("repos remove") === true ? (
              <SurfaceGroup divided={false}>
                <SurfaceRow className="flex flex-col gap-2">
                  <label className="flex flex-col gap-1 text-xs text-muted-foreground">
                    Repo paths (one per line)
                    <Textarea
                      value={repoPaths}
                      onChange={(e) => onRepoPathsChange(e.currentTarget.value)}
                      placeholder={"path/to/repo\npath/to/other-checkout"}
                      rows={2}
                    />
                  </label>
                  <div className="flex gap-1.5">
                    {canReposMutation("repos add") === true ? (
                      <Button
                        size="xs"
                        variant="secondary"
                        disabled={busy || parsedRepoPaths.length === 0}
                        onClick={onAddRepos}
                      >
                        Add repos
                      </Button>
                    ) : null}
                    {canReposMutation("repos remove") === true ? (
                      <Button
                        size="xs"
                        variant="secondary"
                        disabled={busy || parsedRepoPaths.length === 0}
                        onClick={onRemoveRepos}
                      >
                        Remove repos
                      </Button>
                    ) : null}
                  </div>
                </SurfaceRow>
              </SurfaceGroup>
            ) : null}
          </>
        ) : null}
      </SurfaceSection>

      {/* Settings */}
      <SurfaceSection title="Settings">
        {settingsSupported === null ? (
          <SurfaceSkeletonRows rows={2} />
        ) : settingsSupported === false ? (
          <SurfaceGroup>
            <SurfaceRow title="Not supported by this plugin version" />
          </SurfaceGroup>
        ) : settingsLoading && settings === null ? (
          <SurfaceSkeletonRows rows={2} />
        ) : settingsError !== null ? (
          <SurfaceGroup>
            <SurfaceRow title="Settings unavailable" description={settingsError} />
          </SurfaceGroup>
        ) : settings?.settings != null ? (
          Object.keys(settings.settings).length === 0 ? (
            <SurfaceGroup>
              <SurfaceRow title="No settings overrides" />
            </SurfaceGroup>
          ) : (
            <SurfaceGroup>
              {Object.entries(settings.settings).map(([key, value]) => (
                <SurfaceRow
                  key={key}
                  className="flex items-center gap-2"
                >
                  <span className="shrink-0 font-mono text-xs text-muted-foreground">
                    {key}
                  </span>
                  <span className="min-w-0 flex-1 truncate font-mono text-sm text-foreground">
                    {value}
                  </span>
                  {canSettingsMutation("settings unset") === true ? (
                    <Button
                      size="xs"
                      variant="ghost"
                      disabled={busy}
                      onClick={() => onUnsetSetting(key)}
                    >
                      Unset
                    </Button>
                  ) : null}
                </SurfaceRow>
              ))}
            </SurfaceGroup>
          )
        ) : null}
        {canSettingsMutation("settings set") === true ? (
          <SurfaceGroup divided={false}>
            <SurfaceRow>
              <div className="flex flex-col gap-2 sm:flex-row sm:items-end">
                <label className="flex w-40 shrink-0 flex-col gap-1 text-xs text-muted-foreground">
                  Key
                  <Input
                    value={settingKey}
                    onChange={(e) => onSettingKeyChange(e.currentTarget.value)}
                    placeholder="display.title"
                  />
                </label>
                <label className="flex min-w-0 flex-1 flex-col gap-1 text-xs text-muted-foreground">
                  Value
                  <Input
                    value={settingValue}
                    onChange={(e) => onSettingValueChange(e.currentTarget.value)}
                  />
                </label>
                <Button
                  size="sm"
                  variant="secondary"
                  disabled={
                    busy || settingKey.trim() === "" || settingValue.trim() === ""
                  }
                  onClick={onSetSetting}
                >
                  Set
                </Button>
              </div>
            </SurfaceRow>
          </SurfaceGroup>
        ) : null}
      </SurfaceSection>
    </div>
  );
}

function DetailSection({
  machine,
  project,
  cap,
  refreshKey,
  onChanged,
}: {
  machine: string;
  project: Project;
  cap: ProjectsCapability | null | undefined;
  refreshKey: number;
  onChanged: () => void;
}) {
  const reposSupported = projectsSupports(cap, "repos");
  const settingsSupported = projectsSupports(cap, "settings");

  const [repos, setRepos] = useState<ProjectReposResult | null>(null);
  const [reposError, setReposError] = useState<string | null>(null);
  const [reposLoading, setReposLoading] = useState(false);
  const [settings, setSettings] = useState<ProjectSettingsResult | null>(null);
  const [settingsError, setSettingsError] = useState<string | null>(null);
  const [settingsLoading, setSettingsLoading] = useState(false);
  const [titleDraft, setTitleDraft] = useState(project.title);
  const [repoPaths, setRepoPaths] = useState("");
  const [settingKey, setSettingKey] = useState("");
  const [settingValue, setSettingValue] = useState("");
  const mutations = useProjectsMutation();

  useEffect(() => {
    setTitleDraft(project.title);
  }, [project.id, project.title]);

  const loadRepos = useCallback(() => {
    setReposLoading(true);
    setReposError(null);
    fetchProjectRepos(machine, project.id)
      .then(setRepos)
      .catch((err: unknown) => {
        setRepos(null);
        setReposError(projectsErrorText(err));
      })
      .finally(() => setReposLoading(false));
  }, [machine, project.id]);

  const loadSettings = useCallback(() => {
    setSettingsLoading(true);
    setSettingsError(null);
    fetchProjectSettings(machine, project.id)
      .then(setSettings)
      .catch((err: unknown) => {
        setSettings(null);
        setSettingsError(projectsErrorText(err));
      })
      .finally(() => setSettingsLoading(false));
  }, [machine, project.id]);

  useEffect(() => {
    setRepos(null);
    setSettings(null);
    if (reposSupported === true) loadRepos();
    if (settingsSupported === true) loadSettings();
  }, [loadRepos, loadSettings, reposSupported, settingsSupported, refreshKey]);

  const parsedRepoPaths = repoPaths
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line !== "");

  const mutate = (action: () => Promise<string | void>) => {
    void mutations.run(async () => {
      const note = await action();
      onChanged();
      return note;
    });
  };

  return (
    <ProjectsDetailView
      cap={cap}
      project={project}
      repos={repos}
      reposError={reposError}
      reposLoading={reposLoading}
      settings={settings}
      settingsError={settingsError}
      settingsLoading={settingsLoading}
      titleDraft={titleDraft}
      repoPaths={repoPaths}
      settingKey={settingKey}
      settingValue={settingValue}
      busy={mutations.busy}
      onTitleDraftChange={setTitleDraft}
      onRepoPathsChange={setRepoPaths}
      onSettingKeyChange={setSettingKey}
      onSettingValueChange={setSettingValue}
      onRename={() =>
        mutate(async () => {
          await updateProject(machine, project.id, { title: titleDraft.trim() });
          return `Renamed to "${titleDraft.trim()}"`;
        })
      }
      onFlag={(flag, label) =>
        mutate(async () => {
          await setProjectFlag(machine, flag, project.id);
          return `${label} ${project.id}`;
        })
      }
      onAddRepos={() =>
        mutate(async () => {
          const r = await addProjectRepos(machine, project.id, parsedRepoPaths);
          return `Added repos to ${r.project.id}`;
        })
      }
      onRemoveRepos={() =>
        mutate(async () => {
          const r = await removeProjectRepos(machine, project.id, parsedRepoPaths);
          return `Removed repos from ${r.project.id}`;
        })
      }
      onSetSetting={() =>
        mutate(async () => {
          await setProjectSetting(machine, project.id, settingKey.trim(), settingValue);
          return `Set ${settingKey.trim()}`;
        })
      }
      onUnsetSetting={(key) =>
        mutate(async () => {
          await unsetProjectSetting(machine, project.id, key);
          return `Unset ${key}`;
        })
      }
    />
  );
}

/* ----------------------------- discover ------------------------------- */

export interface ProjectsDiscoverViewProps {
  cap: ProjectsCapability | null | undefined;
  result: ProjectsDiscoverResult | null;
  loading: boolean;
  busyRoot: string | null;
  onLoad: () => void;
  onRegisterRepo: (root: string) => void;
}

export function ProjectsDiscoverView({
  cap,
  result,
  loading,
  busyRoot,
  onLoad,
  onRegisterRepo,
}: ProjectsDiscoverViewProps) {
  const supported = projectsSupports(cap, "discover");
  const canRegister = projectsSupportsMutation(cap, "register");

  if (cap === null) {
    return (
      <SurfaceSection title="Discover">
        <SurfaceGroup>
          <SurfaceRow
            title="Projects plugin unavailable"
            description="Install or enable rebuildup.projects on this host and reopen."
          />
        </SurfaceGroup>
      </SurfaceSection>
    );
  }
  if (supported === null) {
    return (
      <SurfaceSection title="Discover">
        <SurfaceSkeletonRows rows={2} />
      </SurfaceSection>
    );
  }
  if (supported === false) {
    return (
      <SurfaceSection title="Discover">
        <SurfaceGroup>
          <SurfaceRow title="Not supported by this plugin version" />
        </SurfaceGroup>
      </SurfaceSection>
    );
  }

  return (
    <SurfaceSection
      title="Discover"
      description="Git repositories found in session panes that are not yet registered."
      action={
        <Button
          size="icon-sm"
          variant="secondary"
          disabled={loading}
          onClick={onLoad}
          aria-label={
            result === null ? "Discover repositories" : "Refresh discovery results"
          }
          title={
            result === null
              ? "Find git repositories in session panes"
              : "Re-run repository discovery"
          }
        >
          {result === null ? (
            <FolderSearchIcon className={loading ? "animate-spin" : undefined} />
          ) : (
            <RefreshCwIcon className={loading ? "animate-spin" : undefined} />
          )}
        </Button>
      }
    >
      {result === null ? null : result.repos.length === 0 && result.skipped.length === 0 ? (
        <SurfaceGroup>
          <SurfaceRow title="No git repositories found in session panes" />
        </SurfaceGroup>
      ) : (
        <SurfaceGroup>
          {result.repos.map((repo) => (
            <SurfaceRow key={repo.root} className="flex items-center gap-2">
              <div className="min-w-0 flex-1">
                <div className="truncate font-mono text-sm text-foreground">
                  {repo.root}
                </div>
                <div className="truncate text-xs text-muted-foreground">
                  {repo.remote ?? "no remote"} · cwd {repo.cwd}
                </div>
              </div>
              {repo.registered_project_id !== null ? (
                <span className="font-mono text-2xs text-muted-foreground">{repo.registered_project_id}</span>
              ) : canRegister === true ? (
                <Button
                  size="xs"
                  variant="ghost"
                  disabled={busyRoot !== null}
                  onClick={() => onRegisterRepo(repo.root)}
                >
                  Register
                </Button>
              ) : null}
            </SurfaceRow>
          ))}
          {result.skipped.map((entry) => (
            <SurfaceRow key={entry.cwd}>
              <p className="text-xs text-muted-foreground">
                {entry.cwd} — skipped ({entry.reason})
              </p>
            </SurfaceRow>
          ))}
        </SurfaceGroup>
      )}
    </SurfaceSection>
  );
}

function DiscoverSection({
  machine,
  cap,
  onRegistered,
}: {
  machine: string;
  cap: ProjectsCapability | null | undefined;
  onRegistered: (projectId: string) => void;
}) {
  const [result, setResult] = useState<ProjectsDiscoverResult | null>(null);
  const [loading, setLoading] = useState(false);
  const [busyRoot, setBusyRoot] = useState<string | null>(null);

  const load = useCallback(() => {
    setLoading(true);
    fetchProjectsDiscover(machine)
      .then(setResult)
      .catch((err: unknown) => {
        setResult(null);
        pushNotice({
          kind: "error",
          title: "Discover failed",
          body: projectsErrorText(err),
        });
      })
      .finally(() => setLoading(false));
  }, [machine]);

  return (
    <ProjectsDiscoverView
      cap={cap}
      result={result}
      loading={loading}
      busyRoot={busyRoot}
      onLoad={load}
      onRegisterRepo={(root) => {
        setBusyRoot(root);
        void registerProject(machine, { path: root })
          .then((r) => {
            pushNotice({
              kind: "info",
              title: `Registered "${r.project.title}"`,
            });
            onRegistered(r.project.id);
            load();
          })
          .catch((err: unknown) =>
            pushNotice({
              kind: "error",
              title: "Register failed",
              body: projectsErrorText(err),
            }),
          )
          .finally(() => setBusyRoot(null));
      }}
    />
  );
}

/* ----------------------------- register ------------------------------- */

export interface ProjectsRegisterViewProps {
  cap: ProjectsCapability | null | undefined;
  path: string;
  title: string;
  id: string;
  busy: boolean;
  onPathChange: (value: string) => void;
  onTitleChange: (value: string) => void;
  onIdChange: (value: string) => void;
  onRegister: () => void;
}

export function ProjectsRegisterView({
  cap,
  path,
  title,
  id,
  busy,
  onPathChange,
  onTitleChange,
  onIdChange,
  onRegister,
}: ProjectsRegisterViewProps) {
  const canRegister = projectsSupportsMutation(cap, "register");

  if (canRegister !== true) return null;

  return (
    <SurfaceSection title="Register project">
      <SurfaceGroup divided={false}>
        <SurfaceRow>
          {/* Repo path spans two of four columns: it carries a
              filesystem path and needs more room than the optional
              Title/Id fields (issue #480). */}
          <div className="grid gap-2 sm:grid-cols-4">
            <label className="flex min-w-0 flex-col gap-1 text-xs text-muted-foreground sm:col-span-2">
              Repo path
              <Input
                value={path}
                onChange={(e) => onPathChange(e.currentTarget.value)}
                placeholder="path/to/repo"
              />
            </label>
            <label className="flex min-w-0 flex-col gap-1 text-xs text-muted-foreground">
              Title
              <Input
                value={title}
                onChange={(e) => onTitleChange(e.currentTarget.value)}
                placeholder="optional"
              />
            </label>
            <label className="flex min-w-0 flex-col gap-1 text-xs text-muted-foreground">
              Id
              <Input
                value={id}
                onChange={(e) => onIdChange(e.currentTarget.value)}
                placeholder="optional"
              />
            </label>
          </div>
          <div className="mt-2 flex">
            <Button
              size="sm"
              variant="secondary"
              disabled={busy || path.trim() === ""}
              onClick={onRegister}
            >
              Register
            </Button>
          </div>
        </SurfaceRow>
      </SurfaceGroup>
    </SurfaceSection>
  );
}

function RegisterSection({
  machine,
  cap,
  onRegistered,
}: {
  machine: string;
  cap: ProjectsCapability | null | undefined;
  onRegistered: (projectId: string) => void;
}) {
  const [path, setPath] = useState("");
  const [title, setTitle] = useState("");
  const [id, setId] = useState("");
  const [busy, setBusy] = useState(false);

  return (
    <ProjectsRegisterView
      cap={cap}
      path={path}
      title={title}
      id={id}
      busy={busy}
      onPathChange={setPath}
      onTitleChange={setTitle}
      onIdChange={setId}
      onRegister={() => {
        setBusy(true);
        void registerProject(machine, {
          path: path.trim(),
          ...(title.trim() !== "" ? { title: title.trim() } : {}),
          ...(id.trim() !== "" ? { id: id.trim() } : {}),
        })
          .then((r) => {
            pushNotice({
              kind: "info",
              title: `Registered "${r.project.title}"`,
            });
            setPath("");
            setTitle("");
            setId("");
            onRegistered(r.project.id);
          })
          .catch((err: unknown) =>
            pushNotice({
              kind: "error",
              title: "Register failed",
              body: projectsErrorText(err),
            }),
          )
          .finally(() => setBusy(false));
      }}
    />
  );
}

/* ------------------------------ surface ------------------------------- */

export interface ProjectsSurfaceViewProps {
  machine: string;
  cap: ProjectsCapability | null | undefined;
  list: ProjectsListResult | null;
  listError: string | null;
  listLoading: boolean;
  showArchived: boolean;
  selectedId: string | null;
  onShowArchivedChange: (value: boolean) => void;
  onRefreshList: () => void;
  onSelectProject: (id: string) => void;
  detailSection: ReactNode;
  discoverSection: ReactNode;
  registerSection: ReactNode;
}

/**
 * Projects registry surface view — pure render over prop-driven
 * section state; the container mounts the fetching section
 * containers, the fixture mounts the pure section views.
 */
export function ProjectsSurfaceView({
  machine,
  cap,
  list,
  listError,
  listLoading,
  showArchived,
  selectedId,
  onShowArchivedChange,
  onRefreshList,
  onSelectProject,
  detailSection,
  discoverSection,
  registerSection,
}: ProjectsSurfaceViewProps) {
  const listSupported = projectsSupports(cap, "list");

  return (
    <div className="flex h-full min-h-0 flex-col">
      <DialogPanel scrollAreaClassName="min-h-0 flex-1">
        <p className="text-sm text-muted-foreground">
          Project registry on {machine} via the host's projects plugin —
          multi-repo grouping, pin/archive, settings overrides.
        </p>
        <div className="flex flex-col gap-6">
          <SurfaceSection
            title="Projects"
            action={
              <div className="flex items-center gap-2">
                <label className="flex items-center gap-2 text-xs text-muted-foreground">
                  <Switch checked={showArchived} onCheckedChange={onShowArchivedChange} />
                  Show archived
                </label>
                <Button
                  size="icon-sm"
                  variant="ghost"
                  aria-label="Refresh projects"
                  onClick={onRefreshList}
                >
                  <RefreshCwIcon className="size-3.5" />
                </Button>
              </div>
            }
          >
            {listSupported === null ? (
              <SurfaceSkeletonRows />
            ) : listSupported === false ? (
              <SurfaceGroup>
                <SurfaceRow title="Not supported by this plugin version" />
              </SurfaceGroup>
            ) : listLoading && list === null ? (
              <SurfaceSkeletonRows />
            ) : listError !== null ? (
              <SurfaceGroup>
                <SurfaceRow title="List failed" description={listError} />
              </SurfaceGroup>
            ) : list !== null && list.projects.length === 0 ? (
              <SurfaceGroup>
                <SurfaceRow
                  title="No projects registered"
                  description="Discover repos from session panes or register a repo path below."
                />
              </SurfaceGroup>
            ) : (
              <SurfaceGroup>
                {list?.projects.map((project) => (
                  <ProjectRow
                    key={project.id}
                    project={project}
                    selected={selectedId === project.id}
                    onSelect={() => onSelectProject(project.id)}
                  />
                ))}
              </SurfaceGroup>
            )}
          </SurfaceSection>

          {detailSection}
          {discoverSection}
          {registerSection}
        </div>
      </DialogPanel>
    </div>
  );
}

/**
 * Projects registry surface. `machine` is the owning host — the registry
 * is host-global, so no pane/workspace context is needed.
 * Issue #333: docked right-panel surface (was ProjectsDialog).
 */
export function ProjectsSurface({
  machine,
}: {
  machine: string;
}) {
  const [cap, setCap] = useState<ProjectsCapability | null | undefined>(undefined);
  const [list, setList] = useState<ProjectsListResult | null>(null);
  const [listError, setListError] = useState<string | null>(null);
  const [listLoading, setListLoading] = useState(false);
  const [showArchived, setShowArchived] = useState(false);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [refreshKey, setRefreshKey] = useState(0);

  useEffect(() => {
    let cancelled = false;
    setCap(undefined);
    projectsCapability(machine).then((next) => {
      if (!cancelled) setCap(next);
    });
    return () => {
      cancelled = true;
    };
  }, [machine]);

  const listSupported = projectsSupports(cap, "list");

  const loadList = useCallback(() => {
    setListLoading(true);
    setListError(null);
    fetchProjectsList(machine, { all: showArchived })
      .then(setList)
      .catch((err: unknown) => {
        setList(null);
        setListError(projectsErrorText(err));
      })
      .finally(() => setListLoading(false));
  }, [machine, showArchived]);

  useEffect(() => {
    setList(null);
    setSelectedId(null);
    if (listSupported === true) loadList();
  }, [loadList, listSupported, refreshKey]);

  const selected = list?.projects.find((p) => p.id === selectedId) ?? null;
  const bump = useCallback(() => setRefreshKey((k) => k + 1), []);
  const onRegistered = useCallback((id: string) => {
    setSelectedId(id);
    bump();
  }, [bump]);

  return (
    <ProjectsSurfaceView
      machine={machine}
      cap={cap}
      list={list}
      listError={listError}
      listLoading={listLoading}
      showArchived={showArchived}
      selectedId={selectedId}
      onShowArchivedChange={setShowArchived}
      onRefreshList={bump}
      onSelectProject={setSelectedId}
      detailSection={
        selected !== null ? (
          <SurfaceSection title={selected.title}>
            <DetailSection
              machine={machine}
              project={selected}
              cap={cap}
              refreshKey={refreshKey}
              onChanged={bump}
            />
          </SurfaceSection>
        ) : null
      }
      discoverSection={
        <DiscoverSection machine={machine} cap={cap} onRegistered={onRegistered} />
      }
      registerSection={
        <RegisterSection machine={machine} cap={cap} onRegistered={onRegistered} />
      }
    />
  );
}

/* ------------------------------ fixture -------------------------------- */

/** Serializable capability fixture — `commands`/`mutationCommands`
 *  arrive as arrays and rebuild the `Set`s the view gates on. */
export interface ProjectsCapabilityFixture {
  contractOk?: boolean;
  contract?: string;
  commands?: string[];
  mutationCommands?: string[];
  readOnly?: boolean;
}

export interface ProjectsDetailFixture {
  project: Project;
  repos?: ProjectReposResult | null;
  reposError?: string | null;
  reposLoading?: boolean;
  settings?: ProjectSettingsResult | null;
  settingsError?: string | null;
  settingsLoading?: boolean;
  titleDraft?: string;
  repoPaths?: string;
  settingKey?: string;
  settingValue?: string;
  busy?: boolean;
}

export interface ProjectsDiscoverFixture {
  result?: ProjectsDiscoverResult | null;
  loading?: boolean;
  busyRoot?: string | null;
}

export interface ProjectsRegisterFixture {
  path?: string;
  title?: string;
  id?: string;
  busy?: boolean;
}

export interface ProjectsSurfaceFixtureProps {
  machine?: string;
  /** `undefined` = capability probe in flight; `null` = boundary failure. */
  cap?: ProjectsCapabilityFixture | null;
  list?: ProjectsListResult | null;
  listError?: string | null;
  listLoading?: boolean;
  showArchived?: boolean;
  selectedId?: string | null;
  detail?: ProjectsDetailFixture | null;
  discover?: ProjectsDiscoverFixture | null;
  register?: ProjectsRegisterFixture | null;
}

function capFromFixture(fix: ProjectsCapabilityFixture): ProjectsCapability {
  return {
    contractOk: fix.contractOk ?? true,
    contract: fix.contract ?? "herdr-plugins.projects/v1",
    commands: new Set(fix.commands ?? []),
    mutationCommands: new Set(fix.mutationCommands ?? []),
    readOnly: fix.readOnly ?? false,
  };
}

/**
 * Fixture wrapper — mounts `ProjectsSurfaceView` with prop-driven
 * list/detail/discover/register state and local selection/form state
 * so every view branch (capability probe, unsupported plugin, list
 * loading/error/empty/ready, project detail with repos+settings,
 * discover results, register form) renders without `plugin_call`.
 */
export function ProjectsSurfaceFixture({
  machine = "local",
  cap,
  list = null,
  listError = null,
  listLoading = false,
  showArchived = false,
  selectedId: selectedIdProp = null,
  detail = null,
  discover = null,
  register = null,
}: ProjectsSurfaceFixtureProps) {
  const capability =
    cap === undefined ? undefined : cap === null ? null : capFromFixture(cap);

  const [showArchivedState, setShowArchivedState] = useState(showArchived);
  const [selectedId, setSelectedId] = useState<string | null>(selectedIdProp);

  const [titleDraft, setTitleDraft] = useState(detail?.titleDraft ?? detail?.project.title ?? "");
  const [repoPaths, setRepoPaths] = useState(detail?.repoPaths ?? "");
  const [settingKey, setSettingKey] = useState(detail?.settingKey ?? "");
  const [settingValue, setSettingValue] = useState(detail?.settingValue ?? "");

  const [regPath, setRegPath] = useState(register?.path ?? "");
  const [regTitle, setRegTitle] = useState(register?.title ?? "");
  const [regId, setRegId] = useState(register?.id ?? "");

  const selectedProject =
    (list?.projects ?? []).find((p) => p.id === selectedId) ??
    (detail?.project.id === selectedId ? detail.project : null);

  const detailSection =
    selectedProject !== null && detail !== null ? (
      <SurfaceSection title={selectedProject.title}>
        <ProjectsDetailView
          cap={capability}
          project={selectedProject}
          repos={detail.repos ?? null}
          reposError={detail.reposError ?? null}
          reposLoading={detail.reposLoading ?? false}
          settings={detail.settings ?? null}
          settingsError={detail.settingsError ?? null}
          settingsLoading={detail.settingsLoading ?? false}
          titleDraft={titleDraft}
          repoPaths={repoPaths}
          settingKey={settingKey}
          settingValue={settingValue}
          busy={detail.busy ?? false}
          onTitleDraftChange={setTitleDraft}
          onRepoPathsChange={setRepoPaths}
          onSettingKeyChange={setSettingKey}
          onSettingValueChange={setSettingValue}
          onRename={() => {}}
          onFlag={() => {}}
          onAddRepos={() => {}}
          onRemoveRepos={() => {}}
          onSetSetting={() => {}}
          onUnsetSetting={() => {}}
        />
      </SurfaceSection>
    ) : null;

  return (
    <ProjectsSurfaceView
      machine={machine}
      cap={capability}
      list={list}
      listError={listError}
      listLoading={listLoading}
      showArchived={showArchivedState}
      selectedId={selectedId}
      onShowArchivedChange={setShowArchivedState}
      onRefreshList={() => {}}
      onSelectProject={setSelectedId}
      detailSection={detailSection}
      discoverSection={
        <ProjectsDiscoverView
          cap={capability}
          result={discover?.result ?? null}
          loading={discover?.loading ?? false}
          busyRoot={discover?.busyRoot ?? null}
          onLoad={() => {}}
          onRegisterRepo={() => {}}
        />
      }
      registerSection={
        <ProjectsRegisterView
          cap={capability}
          path={regPath}
          title={regTitle}
          id={regId}
          busy={register?.busy ?? false}
          onPathChange={setRegPath}
          onTitleChange={setRegTitle}
          onIdChange={setRegId}
          onRegister={() => {}}
        />
      }
    />
  );
}

/* --------------------------- story fixture ---------------------------- */

/**
 * Story-fixture props (issue #939): JSON-safe stand-in for the
 * `plugin_call` docs `ProjectsSurface` resolves through
 * `projectsCapability`/`fetchProjectsList`. `capability: null` makes
 * every call reject (plugin unavailable chrome); `list.error` makes
 * the `list` call reject with a classified plugin error. `selectedId`
 * is component-local state, so `DetailSection` never mounts in a
 * static story — recorded diff. Discover results and every mutation
 * are interaction-layer (#940).
 */
export interface ProjectsSurfaceStoryFixtureProps {
  machine?: string;
  capability?: {
    contract?: string;
    commands?: string[];
    mutationCommands?: string[];
    readOnly?: boolean;
  } | null;
  list?: {
    projects?: Project[];
    generatedAt?: string | null;
    /** When set, the `list` call rejects with `plugin_error` + this detail. */
    error?: string;
  };
}

const STORY_PROJECTS_CONTRACT = "herdr-plugins.projects/v1";

export function ProjectsSurfaceStoryFixture(props: ProjectsSurfaceStoryFixtureProps) {
  const machine = props.machine ?? "local";
  const capability = props.capability;
  const list = props.list;
  seedProjectsPluginCallForStory(machine, async (command) => {
    if (command === "capability") {
      if (capability === null) {
        throw new Error("story: plugin_call unavailable");
      }
      const cap = capability ?? {};
      return {
        contract: cap.contract ?? STORY_PROJECTS_CONTRACT,
        command: "capability",
        commands: cap.commands ?? [
          "capability",
          "list",
          "show",
          "discover",
          "repos",
          "settings",
        ],
        mutation_commands: cap.mutationCommands ?? [
          "update",
          "register",
          "pin",
          "unpin",
          "archive",
          "unarchive",
          "settings set",
          "settings unset",
          "repos add",
          "repos remove",
        ],
        read_only: cap.readOnly ?? false,
      };
    }
    if (command === "list") {
      if (list?.error !== undefined) {
        throw Object.assign(new Error("story: seeded list failure"), {
          code: "plugin_error",
          detail: list.error,
        });
      }
      return {
        contract: STORY_PROJECTS_CONTRACT,
        command: "list",
        projects: list?.projects ?? [],
        generated_at: list?.generatedAt ?? null,
      };
    }
    throw Object.assign(new Error(`story: unseeded command ${command}`), {
      code: "plugin_bad_output",
    });
  });
  return <ProjectsSurface machine={machine} />;
}
