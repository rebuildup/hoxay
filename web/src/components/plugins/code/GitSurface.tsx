import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  ArrowDownToLineIcon,
  ArrowUpFromLineIcon,
  ChevronDownIcon,
  ChevronUpIcon,
} from "lucide-react";
import { StatusBadge } from "../../ui/feedback/status-badge.tsx";
import { Button } from "../../ui/actions/button.tsx";
import { Input, Label, Textarea } from "../../ui/fields/input.tsx";
import { Switch } from "../../ui/actions/switch.tsx";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "../../ui/fields/select.tsx";
import { Toggle, ToggleGroup } from "../../ui/actions/toggle-group.tsx";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../ui/overlays/tooltip.tsx";
import { DialogPanel } from "../../ui/overlays/dialog.tsx";
import { RefreshIcon } from "../../ui/actions/refresh-icon.tsx";
import {
  MutationFeedback,
  SurfaceDetailsSection,
  SurfaceEmpty,
  SurfaceGroupHeader,
  SurfaceLoadingRows,
  SurfaceNote,
} from "../surfaceLayout.tsx";
import {
  classifyForgeError,
  classifyGitError,
  fetchGitCompare,
  fetchGitDiff,
  fetchGitFiles,
  fetchGitLog,
  fetchGitPrList,
  fetchGitPrStatus,
  fetchGitPrView,
  gitBranchCreate,
  gitBranchSwitch,
  gitCapability,
  gitCommit,
  gitFetch,
  gitPrCreate,
  gitPush,
  gitRemote,
  gitStage,
  gitUnstage,
  gitUpstream,
  useGitStatus,
  type GitBranchResult,
  type GitCapability,
  type GitCommitResult,
  type GitCompareResult,
  type GitDiffResult,
  type GitFetchResult,
  type GitFileEntry,
  type GitFilesResult,
  type GitLogCommit,
  type GitLogResult,
  type GitPrCreateResult,
  type GitPrListResult,
  type GitPrStatusResult,
  type GitPrView,
  type GitPrViewResult,
  type GitPushResult,
  type GitRemoteResult,
  type GitStageResult,
  type GitStatusReport,
  type GitStatusState,
  type GitUpstreamResult,
} from "../../../shell/plugins/code/git.ts";
import type { PaneInfo } from "../../../../../shared/protocol.ts";

/**
 * Injectable plugin I/O for the surface (issue #939): every fetch and
 * mutation the sections issue flows through this bag so the story
 * fixture can mount the real view tree with prop-driven results while
 * the product container binds the real `git.ts` functions. Keeping the
 * calls behind `io` preserves every loading/error/empty/mutation
 * branch — nothing is stubbed at the render layer.
 */
export interface GitSurfaceIo {
  fetchGitDiff: typeof fetchGitDiff;
  fetchGitFiles: typeof fetchGitFiles;
  fetchGitLog: typeof fetchGitLog;
  fetchGitCompare: typeof fetchGitCompare;
  fetchGitPrStatus: typeof fetchGitPrStatus;
  fetchGitPrList: typeof fetchGitPrList;
  fetchGitPrView: typeof fetchGitPrView;
  gitStage: typeof gitStage;
  gitUnstage: typeof gitUnstage;
  gitCommit: typeof gitCommit;
  gitBranchCreate: typeof gitBranchCreate;
  gitBranchSwitch: typeof gitBranchSwitch;
  gitUpstream: typeof gitUpstream;
  gitRemote: typeof gitRemote;
  gitFetch: typeof gitFetch;
  gitPush: typeof gitPush;
  gitPrCreate: typeof gitPrCreate;
}

const REAL_GIT_IO: GitSurfaceIo = {
  fetchGitDiff,
  fetchGitFiles,
  fetchGitLog,
  fetchGitCompare,
  fetchGitPrStatus,
  fetchGitPrList,
  fetchGitPrView,
  gitStage,
  gitUnstage,
  gitCommit,
  gitBranchCreate,
  gitBranchSwitch,
  gitUpstream,
  gitRemote,
  gitFetch,
  gitPush,
  gitPrCreate,
};

const UNAVAILABLE_LABELS: Record<string, string> = {
  not_installed: "git plugin not installed",
  disabled: "git plugin disabled",
  incompatible: "git contract incompatible",
  unreachable: "git host unreachable",
  error: "git unavailable",
};

const REPO_ERROR_LABELS: Record<string, string> = {
  not_a_repo: "not a git repository",
  bare_repo: "bare repository (no work tree)",
  git_missing: "git not found on the host",
  pane_not_found: "pane no longer exists",
  no_pane_cwd: "pane has no working directory",
  timeout: "git command timed out",
  // Exit-2 contract usage error: our argv or a plugin/contract mismatch —
  // never a repository state, so it must not read like a git failure.
  usage: "plugin usage error",
  git_error: "git error",
  gh_missing: "gh CLI not found on the host",
  gh_error: "gh error — check `gh auth status` on the host",
};

function repoErrorLabel(code: string): string {
  return REPO_ERROR_LABELS[code] ?? `git error (${code})`;
}

/** One-line classified reason for a failed plugin call. */
function gitErrorText(
  error: unknown,
  classify: (e: unknown) => ReturnType<typeof classifyGitError> = classifyGitError,
): string {
  const classified = classify(error);
  if (classified.kind === "unavailable") {
    return (
      UNAVAILABLE_LABELS[classified.reason] ??
      UNAVAILABLE_LABELS["error"] ??
      "git unavailable"
    );
  }
  return `${repoErrorLabel(classified.code)}${classified.detail ? ` — ${classified.detail}` : ""}`;
}

/** True when the host's plugin advertises `command`; null cap = probe failed. */
function supports(cap: GitCapability | null | undefined, command: string): boolean | null {
  if (cap === undefined) return null; // still probing
  if (cap === null) return false;
  return cap.commands.has(command);
}

/** Same probe against `mutation_commands` (stage/commit/branch/…). */
function supportsMutation(
  cap: GitCapability | null | undefined,
  command: string,
): boolean | null {
  if (cap === undefined) return null;
  if (cap === null) return false;
  return cap.mutationCommands.has(command);
}

const UNSUPPORTED_TEXT = "not supported by this plugin version";

/**
 * Shared busy/error/notice state for one mutation control. `run` awaits
 * the plugin call, stores a one-line success notice (or the classified
 * failure — `git_error` messages like "nothing to commit" surface as
 * errors, never as success), and fires `onChanged` so status/files
 * refetch after a successful mutation.
 */
function useGitMutation(onChanged: () => void) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const run = useCallback(
    async (action: () => Promise<string | void>) => {
      setBusy(true);
      setError(null);
      setNotice(null);
      try {
        const note = await action();
        setNotice(note ?? "done");
        onChanged();
      } catch (err: unknown) {
        setError(gitErrorText(err));
      } finally {
        setBusy(false);
      }
    },
    [onChanged],
  );
  return { busy, error, notice, run };
}

/** Capability probe state shared by every section: null = still probing. */
function CapabilityGate({
  cap,
  supported,
}: {
  cap: GitCapability | null | undefined;
  supported: boolean | null;
}) {
  if (cap === null) return <SurfaceNote>git plugin unavailable</SurfaceNote>;
  if (supported === null) return <SurfaceNote>checking plugin capabilities…</SurfaceNote>;
  if (supported === false) return <SurfaceNote>{UNSUPPORTED_TEXT}</SurfaceNote>;
  return null;
}

function StatusBody({ state }: { state: GitStatusState }) {
  if (state.kind === "loading") {
    return <SurfaceLoadingRows label="Loading git status" rows={2} />;
  }
  if (state.kind === "unavailable") {
    return (
      <SurfaceNote>
        {UNAVAILABLE_LABELS[state.reason] ?? UNAVAILABLE_LABELS["error"]}
        {state.detail ? ` — ${state.detail}` : ""}
      </SurfaceNote>
    );
  }
  if (state.kind === "repo_error") {
    return (
      <SurfaceNote tone="error">
        {repoErrorLabel(state.code)}
        {state.detail ? ` — ${state.detail}` : ""}
      </SurfaceNote>
    );
  }
  const { status } = state;
  const { branch, changes, repo, warnings } = status;
  const total = changes.staged + changes.unstaged + changes.untracked + changes.conflicted;
  const aheadBehind =
    branch.upstream !== null && (branch.ahead !== null || branch.behind !== null)
      ? `${branch.ahead ?? 0} ahead / ${branch.behind ?? 0} behind ${branch.upstream}`
      : branch.upstream;
  const linkedWorktree =
    repo.git_common_dir !== "" && repo.git_dir !== "" && repo.git_dir !== repo.git_common_dir;
  return (
    <div className="flex flex-col gap-2 text-xs">
      <div className="flex items-center gap-2">
        <span className="font-mono font-medium">{branch.name}</span>
        {branch.detached ? (
          <span className="rounded-sm bg-muted px-1 py-0.5 text-2xs text-muted-foreground">
            detached
          </span>
        ) : null}
      </div>
      {aheadBehind ? <div className="text-muted-foreground">{aheadBehind}</div> : null}
      <div className="flex flex-wrap gap-x-3 gap-y-1 text-muted-foreground">
        <span>{total} changed</span>
        {changes.staged > 0 ? <span>{changes.staged} staged</span> : null}
        {changes.unstaged > 0 ? <span>{changes.unstaged} unstaged</span> : null}
        {changes.untracked > 0 ? <span>{changes.untracked} untracked</span> : null}
        {changes.conflicted > 0 ? (
          <span className="text-destructive">{changes.conflicted} conflicted</span>
        ) : null}
      </div>
      <Tooltip>
        <TooltipTrigger
          render={
            <div className="truncate font-mono text-2xs text-muted-foreground" />
          }
        >
          {repo.root}
          {linkedWorktree ? " · linked worktree" : ""}
        </TooltipTrigger>
        <TooltipPopup side="bottom" className="max-w-96 break-all">
          {repo.root}
        </TooltipPopup>
      </Tooltip>
      {warnings.map((w) => (
        <div key={w} className="text-2xs text-muted-foreground">
          {w}
        </div>
      ))}
    </div>
  );
}

/* ------------------------------ Changes ------------------------------- */

type FileGroup = "staged" | "unstaged" | "untracked" | "conflicted";

const GROUP_ORDER: FileGroup[] = ["staged", "unstaged", "untracked", "conflicted"];

const GROUP_LABELS: Record<FileGroup, string> = {
  staged: "Staged",
  unstaged: "Unstaged",
  untracked: "Untracked",
  conflicted: "Conflicted",
};

function groupOf(entry: GitFileEntry): FileGroup | null {
  if (entry.kind === "conflicted") return "conflicted";
  if (entry.kind === "untracked" || entry.kind === "ignored") return "untracked";
  if (entry.staged) return "staged";
  if (entry.unstaged) return "unstaged";
  return null;
}

function groupEntries(files: GitFileEntry[]): Map<FileGroup, GitFileEntry[]> {
  const groups = new Map<FileGroup, GitFileEntry[]>();
  for (const group of GROUP_ORDER) groups.set(group, []);
  for (const entry of files) {
    const group = groupOf(entry);
    if (group !== null) groups.get(group)?.push(entry);
  }
  return groups;
}

function statusLetters(entry: GitFileEntry): string {
  const index = entry.index ?? "";
  const worktree = entry.worktree ?? "";
  if (index === "" && worktree === "") {
    switch (entry.kind) {
      case "untracked":
        return "?";
      case "conflicted":
        return "U";
      case "added":
        return "A";
      case "deleted":
        return "D";
      case "renamed":
        return "R";
      case "copied":
        return "C";
      default:
        return "M";
    }
  }
  return `${index}${worktree}`.trimEnd() || "M";
}

function fileLabel(entry: GitFileEntry): string {
  if ((entry.kind === "renamed" || entry.kind === "copied") && entry.old_path !== null) {
    return `${entry.old_path} → ${entry.path}`;
  }
  return entry.path;
}

interface FileSelection {
  path: string;
}

function DiffBody({
  machine,
  paneId,
  staged,
  paths,
  refreshKey,
  emptyLabel,
  io,
}: {
  machine: string;
  paneId: string;
  staged: boolean;
  paths: string[] | undefined;
  refreshKey: number;
  emptyLabel: string;
  io: GitSurfaceIo;
}) {
  const [result, setResult] = useState<GitDiffResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const pathsKey = (paths ?? []).join("\n");

  const load = useCallback(() => {
    setLoading(true);
    setError(null);
    io.fetchGitDiff(machine, paneId, {
      staged,
      paths: pathsKey === "" ? undefined : pathsKey.split("\n"),
      maxBytes: 512 * 1024,
    })
      .then(setResult)
      .catch((err: unknown) => {
        setResult(null);
        setError(gitErrorText(err));
      })
      .finally(() => setLoading(false));
    // pathsKey is the stable serialization of `paths`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [machine, paneId, staged, pathsKey, io]);

  useEffect(() => {
    setResult(null);
    load();
  }, [load, refreshKey]);

  if (loading && result === null) {
    return <SurfaceLoadingRows label="Loading diff" rows={3} />;
  }
  if (error !== null) {
    return <SurfaceNote tone="error">diff unavailable: {error}</SurfaceNote>;
  }
  if (result === null) return null;
  if (result.text.trim() === "") {
    return <SurfaceEmpty title={emptyLabel} className="py-6" />;
  }
  return (
    <div className="flex min-w-0 flex-col gap-1">
      {result.truncated ? (
        <SurfaceNote>
          diff truncated at {result.bytes} bytes — narrow the scope to see the rest
        </SurfaceNote>
      ) : null}
      <pre className="max-h-80 overflow-auto rounded-md border border-border bg-muted/40 p-2 font-mono text-2xs whitespace-pre-wrap break-all">
        {result.text}
      </pre>
    </div>
  );
}

function ChangesSection({
  machine,
  paneId,
  refreshKey,
  cap,
  onChanged,
  io,
}: {
  machine: string;
  paneId: string;
  refreshKey: number;
  cap: GitCapability | null | undefined;
  onChanged: () => void;
  io: GitSurfaceIo;
}) {
  const supported = supports(cap, "files");
  const canStage = supportsMutation(cap, "stage");
  const canUnstage = supportsMutation(cap, "unstage");
  const mutations = useGitMutation(onChanged);
  const [result, setResult] = useState<GitFilesResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [selected, setSelected] = useState<FileSelection | null>(null);
  const [staged, setStaged] = useState(false);

  const load = useCallback(() => {
    setLoading(true);
    setError(null);
    io.fetchGitFiles(machine, paneId)
      .then(setResult)
      .catch((err: unknown) => {
        setResult(null);
        setError(gitErrorText(err));
      })
      .finally(() => setLoading(false));
  }, [machine, paneId, io]);

  useEffect(() => {
    if (supported === true) load();
  }, [load, refreshKey, supported]);

  const groups = useMemo(() => (result ? groupEntries(result.files) : null), [result]);

  if (cap === null || supported === null || supported === false) {
    return <CapabilityGate cap={cap} supported={supported} />;
  }
  if (loading && result === null) {
    return <SurfaceLoadingRows label="Loading changed files" rows={5} />;
  }
  if (error !== null) {
    return <SurfaceNote tone="error">files unavailable: {error}</SurfaceNote>;
  }
  if (result === null) return null;
  if (result.files.length === 0) {
    return <SurfaceEmpty title="No changes" className="py-6" />;
  }

  const diffPaths = selected === null ? undefined : [selected.path];

  const stagePaths = (paths: string[]) =>
    mutations.run(async () => {
      const r = await io.gitStage(machine, paneId, { paths });
      return `staged ${r.paths.length} path${r.paths.length === 1 ? "" : "s"}`;
    });
  const unstagePaths = (paths: string[]) =>
    mutations.run(async () => {
      const r = await io.gitUnstage(machine, paneId, { paths });
      return `unstaged ${r.paths.length} path${r.paths.length === 1 ? "" : "s"}`;
    });

  const scopeValue = selected === null ? "all" : staged ? "staged" : "unstaged";

  return (
    <div className="grid gap-4 sm:grid-cols-2">
      <div className="flex min-w-0 flex-col gap-2">
        {canStage === true || canUnstage === true ? (
          <div className="flex flex-wrap items-center gap-1">
            {canStage === true ? (
              <Button
                size="xs"
                variant="secondary"
                disabled={mutations.busy}
                onClick={() =>
                  void mutations.run(async () => {
                    await io.gitStage(machine, paneId, { all: true });
                    return "staged all changes";
                  })
                }
              >
                Stage all
              </Button>
            ) : null}
            {canUnstage === true ? (
              <Button
                size="xs"
                variant="secondary"
                disabled={mutations.busy}
                onClick={() =>
                  void mutations.run(async () => {
                    await io.gitUnstage(machine, paneId, { all: true });
                    return "unstaged all changes";
                  })
                }
              >
                Unstage all
              </Button>
            ) : null}
          </div>
        ) : null}
        <MutationFeedback error={mutations.error} notice={mutations.notice} />
        <div className="flex max-h-80 flex-col gap-1 overflow-auto pr-1">
          {GROUP_ORDER.map((group) => {
            const entries = groups?.get(group) ?? [];
            if (entries.length === 0) return null;
            const groupPaths = entries.map((e) => e.path);
            const groupStage =
              group !== "conflicted" && group !== "staged" && canStage === true;
            const groupUnstage = group === "staged" && canUnstage === true;
            return (
              <div key={group} className="flex flex-col gap-0.5">
                <SurfaceGroupHeader
                  title={GROUP_LABELS[group]}
                  count={entries.length}
                  actions={
                    <>
                      {groupStage ? (
                        <Button
                          size="icon-xs"
                          variant="ghost"
                          disabled={mutations.busy}
                          onClick={() => void stagePaths(groupPaths)}
                          aria-label={`Stage all ${GROUP_LABELS[group].toLowerCase()} changes`}
                          title="Stage all changes in this group"
                        >
                          <ArrowDownToLineIcon />
                        </Button>
                      ) : null}
                      {groupUnstage ? (
                        <Button
                          size="icon-xs"
                          variant="ghost"
                          disabled={mutations.busy}
                          onClick={() => void unstagePaths(groupPaths)}
                          aria-label={`Unstage all ${GROUP_LABELS[group].toLowerCase()} changes`}
                          title="Unstage all changes in this group"
                        >
                          <ArrowUpFromLineIcon />
                        </Button>
                      ) : null}
                    </>
                  }
                />
                {entries.map((entry) => {
                  const isSelected = selected?.path === entry.path;
                  const fileCanStage =
                    entry.kind !== "conflicted" && (!entry.staged || entry.unstaged);
                  const fileCanUnstage = entry.staged && entry.kind !== "conflicted";
                  return (
                    <div key={`${entry.old_path ?? ""}${entry.path}`} className="flex items-center gap-1">
                      {/* oxlint-disable-next-line herdr-t3/no-raw-control -- file row is a composite selection control with custom chrome, same pattern as T3 file-tree rows */}
                      <button
                        type="button"
                        onClick={() => {
                          setSelected((prev) =>
                            prev !== null && prev.path === entry.path ? null : { path: entry.path },
                          );
                          // Default the diff side to the group the file was
                          // picked from; the toggle can still flip it.
                          if (group === "staged") setStaged(true);
                          else if (group === "unstaged") setStaged(false);
                        }}
                        className={`flex min-w-0 flex-1 items-center gap-1.5 rounded-sm px-1.5 py-1 text-left text-xs outline-none hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring ${
                          isSelected ? "bg-accent" : ""
                        }`}
                      >
                        <span className="shrink-0 font-mono text-2xs text-muted-foreground">
                          {statusLetters(entry)}
                        </span>
                        <span className="min-w-0 flex-1 truncate font-mono">
                          {fileLabel(entry)}
                        </span>
                        {entry.binary === true ? (
                          <StatusBadge size="sm" status="neutral">
                            binary
                          </StatusBadge>
                        ) : null}
                      </button>
                      {fileCanStage && canStage === true ? (
                        <Button
                          size="xs"
                          variant="ghost"
                          disabled={mutations.busy}
                          onClick={() => void stagePaths([entry.path])}
                        >
                          Stage
                        </Button>
                      ) : null}
                      {fileCanUnstage && canUnstage === true ? (
                        <Button
                          size="xs"
                          variant="ghost"
                          disabled={mutations.busy}
                          onClick={() => void unstagePaths([entry.path])}
                        >
                          Unstage
                        </Button>
                      ) : null}
                    </div>
                  );
                })}
              </div>
            );
          })}
        </div>
        <ToggleGroup
          variant="segmented"
          value={[scopeValue]}
          onValueChange={(value) => {
            const next = value[0];
            if (next === "all") setSelected(null);
            else if (next === "staged") setStaged(true);
            else if (next === "unstaged") setStaged(false);
          }}
          aria-label="Diff scope"
        >
          <Toggle value="all">All files</Toggle>
          <Toggle value="unstaged">Unstaged</Toggle>
          <Toggle value="staged">Staged</Toggle>
        </ToggleGroup>
      </div>
      <div className="flex min-w-0 flex-col gap-1">
        <DiffBody
          machine={machine}
          paneId={paneId}
          staged={staged}
          paths={diffPaths}
          refreshKey={refreshKey}
          io={io}
          emptyLabel={
            selected === null
              ? `no ${staged ? "staged" : "unstaged"} changes`
              : `no ${staged ? "staged" : "unstaged"} changes for ${selected.path}`
          }
        />
      </div>
    </div>
  );
}

/* -------------------------------- Commit ------------------------------- */

/**
 * Commit form (issue #228): one `-m` message (required unless
 * `--allow-empty` is explicitly checked) via the `commit` mutation
 * command. `git_error` failures such as "nothing to commit" or a failed
 * hook surface as errors, never as a success notice.
 */
function CommitSection({
  machine,
  paneId,
  cap,
  onChanged,
  io,
}: {
  machine: string;
  paneId: string;
  cap: GitCapability | null | undefined;
  onChanged: () => void;
  io: GitSurfaceIo;
}) {
  const supported = supportsMutation(cap, "commit");
  const [message, setMessage] = useState("");
  const [allowEmpty, setAllowEmpty] = useState(false);
  const mutations = useGitMutation(onChanged);

  if (cap === null || supported === null || supported === false) {
    return <CapabilityGate cap={cap} supported={supported} />;
  }

  // `-m` is required by the contract; `--allow-empty` only permits a
  // commit with no staged changes — it never substitutes for a message.
  const canSubmit = !mutations.busy && message.trim() !== "";

  return (
    <div className="flex max-w-xl flex-col gap-2">
      <Textarea
        value={message}
        onChange={(e) => setMessage(e.currentTarget.value)}
        placeholder="Commit message"
        aria-label="Commit message"
        className="min-h-16"
      />
      <div className="flex items-center gap-2">
        <Switch
          size="sm"
          checked={allowEmpty}
          onCheckedChange={(checked) => setAllowEmpty(checked === true)}
          aria-label="Allow empty commit"
        />
        <Label className="cursor-pointer">Allow empty commit</Label>
        <Button
          size="sm"
          className="ml-auto"
          disabled={!canSubmit}
          onClick={() =>
            void mutations.run(async () => {
              const r = await io.gitCommit(machine, paneId, {
                messages: [message],
                allowEmpty,
              });
              const sha = r.sha.slice(0, 7);
              return r.summary !== "" ? `${sha} ${r.summary}` : `committed ${sha}`;
            })
          }
        >
          {mutations.busy ? "Committing…" : "Commit"}
        </Button>
      </div>
      <MutationFeedback error={mutations.error} notice={mutations.notice} />
    </div>
  );
}

/* ------------------------------- History ------------------------------ */

const LOG_LIMITS = ["25", "50", "100"];

function relativeTime(iso: string | null): string {
  if (iso === null) return "";
  const then = Date.parse(iso);
  if (Number.isNaN(then)) return "";
  const seconds = Math.max(0, Math.floor((Date.now() - then) / 1000));
  if (seconds < 60) return "just now";
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  const days = Math.floor(hours / 24);
  if (days < 30) return `${days}d ago`;
  return new Date(then).toLocaleDateString();
}

function HistorySection({
  machine,
  paneId,
  refreshKey,
  cap,
  io,
}: {
  machine: string;
  paneId: string;
  refreshKey: number;
  cap: GitCapability | null | undefined;
  io: GitSurfaceIo;
}) {
  const supported = supports(cap, "log");
  const [limit, setLimit] = useState("50");
  const [commits, setCommits] = useState<GitLogCommit[]>([]);
  const [hasMore, setHasMore] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);

  const load = useCallback(() => {
    setLoading(true);
    setError(null);
    io.fetchGitLog(machine, paneId, { limit: Number(limit) || 50 })
      .then((next) => {
        setCommits(next.commits);
        setHasMore(next.has_more);
        setLoaded(true);
      })
      .catch((err: unknown) => {
        setCommits([]);
        setHasMore(false);
        setLoaded(true);
        setError(gitErrorText(err));
      })
      .finally(() => setLoading(false));
  }, [machine, paneId, limit, io]);

  useEffect(() => {
    if (supported === true) load();
  }, [load, refreshKey, supported]);

  const loadMore = useCallback(() => {
    setLoadingMore(true);
    io.fetchGitLog(machine, paneId, { limit: Number(limit) || 50, skip: commits.length })
      .then((next) => {
        setCommits((prev) => [...prev, ...next.commits]);
        setHasMore(next.has_more);
      })
      .catch((err: unknown) => setError(gitErrorText(err)))
      .finally(() => setLoadingMore(false));
  }, [machine, paneId, limit, commits.length, io]);

  if (cap === null || supported === null || supported === false) {
    return <CapabilityGate cap={cap} supported={supported} />;
  }

  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center gap-2">
        <Select value={limit} onValueChange={setLimit}>
          <SelectTrigger className="w-20" aria-label="Commit limit">
            <SelectValue>{limit}</SelectValue>
          </SelectTrigger>
          <SelectContent>
            {LOG_LIMITS.map((n) => (
              <SelectItem key={n} value={n}>
                {n}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        {hasMore ? (
          <Button size="xs" variant="ghost" disabled={loadingMore} onClick={loadMore}>
            {loadingMore ? "loading…" : "Load more"}
          </Button>
        ) : null}
      </div>
      {loading && !loaded ? <SurfaceLoadingRows label="Loading history" rows={5} /> : null}
      {error !== null ? <SurfaceNote tone="error">history unavailable: {error}</SurfaceNote> : null}
      {loaded && !loading && commits.length === 0 && error === null ? (
        <SurfaceEmpty title="No commits" className="py-6" />
      ) : null}
      <div className="flex max-h-80 flex-col gap-0.5 overflow-auto">
        {commits.map((commit) => (
          <div key={commit.sha} className="flex items-baseline gap-2 rounded-sm px-1.5 py-1 text-xs">
            <span className="shrink-0 font-mono text-2xs text-muted-foreground">
              {commit.sha.slice(0, 7)}
            </span>
            <span className="min-w-0 flex-1 truncate">{commit.subject}</span>
            <span className="shrink-0 text-2xs text-muted-foreground">
              {commit.author.name}
              {relativeTime(commit.author.date) !== ""
                ? ` · ${relativeTime(commit.author.date)}`
                : ""}
            </span>
          </div>
        ))}
      </div>
    </div>
  );
}

/* ------------------------------- Compare ------------------------------ */

function CompareSection({
  machine,
  paneId,
  refreshKey,
  cap,
  io,
}: {
  machine: string;
  paneId: string;
  refreshKey: number;
  cap: GitCapability | null | undefined;
  io: GitSurfaceIo;
}) {
  const supported = supports(cap, "compare");
  const [base, setBase] = useState("");
  const [head, setHead] = useState("");
  const [result, setResult] = useState<GitCompareResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [ran, setRan] = useState(false);

  const run = useCallback(() => {
    setLoading(true);
    setError(null);
    io.fetchGitCompare(machine, paneId, {
      base: base.trim() === "" ? undefined : base.trim(),
      head: head.trim() === "" ? undefined : head.trim(),
      maxBytes: 256 * 1024,
    })
      .then((next) => {
        setResult(next);
        setRan(true);
      })
      .catch((err: unknown) => {
        setResult(null);
        setRan(true);
        setError(gitErrorText(err));
      })
      .finally(() => setLoading(false));
  }, [machine, paneId, base, head, io]);

  // Lazy-load on first open: compare against upstream by default.
  useEffect(() => {
    if (supported === true && !ran) run();
    // eslint-disable-next-line react-hooks/exhaustive-deps -- run once when the probe resolves; inputs re-run via the Compare button
  }, [supported, ran]);

  useEffect(() => {
    if (refreshKey > 0 && ran) run();
    // eslint-disable-next-line react-hooks/exhaustive-deps -- refreshKey is the explicit invalidation signal; run identity would retrigger on every keystroke
  }, [refreshKey]);

  if (cap === null || supported === null || supported === false) {
    return <CapabilityGate cap={cap} supported={supported} />;
  }

  const range =
    result !== null
      ? `${result.base ?? "…"}…${result.head ?? "…"}`
      : base.trim() !== "" || head.trim() !== ""
        ? `${base.trim() || "HEAD"}…${head.trim() || "HEAD"}`
        : "upstream…HEAD";

  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center gap-1.5">
        <Input
          value={base}
          onChange={(e) => setBase(e.currentTarget.value)}
          placeholder="base (default: upstream)"
          size="compact"
          font="mono"
          className="flex-1"
          aria-label="Compare base revision"
        />
        <span className="text-2xs text-muted-foreground">…</span>
        <Input
          value={head}
          onChange={(e) => setHead(e.currentTarget.value)}
          placeholder="head (default: HEAD)"
          size="compact"
          font="mono"
          className="flex-1"
          aria-label="Compare head revision"
        />
        <Button size="xs" variant="secondary" disabled={loading} onClick={run}>
          {loading ? "Comparing…" : "Compare"}
        </Button>
      </div>
      {loading && result === null ? <SurfaceLoadingRows label="Comparing revisions" rows={3} /> : null}
      {error !== null ? <SurfaceNote tone="error">compare unavailable: {error}</SurfaceNote> : null}
      {result !== null ? (
        <div className="flex flex-col gap-2">
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
            <span className="font-mono">{range}</span>
            {result.ahead !== null || result.behind !== null ? (
              <span>
                {result.ahead ?? 0} ahead / {result.behind ?? 0} behind
              </span>
            ) : null}
            {result.merge_base !== null ? (
              <span className="font-mono text-2xs">
                merge-base {result.merge_base.slice(0, 7)}
              </span>
            ) : null}
          </div>
          {result.stat !== null && result.stat.trim() !== "" ? (
            <pre className="max-h-40 overflow-auto rounded-md border border-border bg-muted/40 p-2 font-mono text-2xs whitespace-pre-wrap break-all">
              {result.stat}
            </pre>
          ) : null}
          {result.files.length > 0 ? (
            <div className="flex max-h-40 flex-col gap-0.5 overflow-auto">
              {result.files.map((file) => (
                <div key={`${file.old_path ?? ""}${file.path}`} className="flex items-center gap-1.5 px-1.5 py-0.5 text-xs">
                  <span className="shrink-0 font-mono text-2xs text-muted-foreground">
                    {file.status}
                  </span>
                  <span className="min-w-0 flex-1 truncate font-mono">
                    {file.old_path !== null ? `${file.old_path} → ${file.path}` : file.path}
                  </span>
                </div>
              ))}
            </div>
          ) : null}
          {result.patch !== null && result.patch.trim() !== "" ? (
            <div className="flex flex-col gap-1">
              {result.patch_truncated ? (
                <SurfaceNote>
                  patch truncated
                  {result.patch_bytes !== null ? ` at ${result.patch_bytes} bytes` : ""} — narrow the
                  range to see the rest
                </SurfaceNote>
              ) : null}
              <pre className="max-h-72 overflow-auto rounded-md border border-border bg-muted/40 p-2 font-mono text-2xs whitespace-pre-wrap break-all">
                {result.patch}
              </pre>
            </div>
          ) : result.files.length === 0 ? (
            <SurfaceEmpty title="No differences" className="py-6" />
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

/* --------------------------------- Sync -------------------------------- */

/** Branch create/switch + upstream + remote/fetch/push (issue #228). */

function BranchBlock({
  machine,
  paneId,
  currentBranch,
  onChanged,
  io,
}: {
  machine: string;
  paneId: string;
  currentBranch: string | null;
  onChanged: () => void;
  io: GitSurfaceIo;
}) {
  const [createName, setCreateName] = useState("");
  const [switchName, setSwitchName] = useState("");
  const [switchAfter, setSwitchAfter] = useState(false);
  const createMut = useGitMutation(onChanged);
  const switchMut = useGitMutation(onChanged);
  const busy = createMut.busy || switchMut.busy;

  return (
    <SurfaceDetailsSection
      title="Branch"
      description={currentBranch !== null ? `current: ${currentBranch}` : undefined}
    >
      <div className="flex flex-col gap-2">
        <div className="flex flex-wrap items-center gap-1.5">
          <Input
            value={createName}
            onChange={(e) => setCreateName(e.currentTarget.value)}
            placeholder="new branch name"
            size="compact"
            font="mono"
            className="w-44"
            aria-label="New branch name"
          />
          <div className="flex items-center gap-1.5">
            <Switch
              size="sm"
              checked={switchAfter}
              onCheckedChange={(checked) => setSwitchAfter(checked === true)}
              aria-label="Switch to new branch"
            />
            <Label className="cursor-pointer">switch after create</Label>
          </div>
          <Button
            size="xs"
            variant="secondary"
            disabled={busy || createName.trim() === ""}
            onClick={() =>
              void createMut.run(async () => {
                const r = await io.gitBranchCreate(machine, paneId, createName.trim(), {
                  switchTo: switchAfter,
                });
                setCreateName("");
                return `created ${r.name}${r.action === "create" && switchAfter ? " (switched)" : ""}`;
              })
            }
          >
            Create
          </Button>
        </div>
        <MutationFeedback error={createMut.error} notice={createMut.notice} />
        <div className="flex flex-wrap items-center gap-1.5">
          <Input
            value={switchName}
            onChange={(e) => setSwitchName(e.currentTarget.value)}
            placeholder="branch to switch to"
            size="compact"
            font="mono"
            className="w-44"
            aria-label="Branch to switch to"
          />
          <Button
            size="xs"
            variant="secondary"
            disabled={busy || switchName.trim() === ""}
            onClick={() =>
              void switchMut.run(async () => {
                const r = await io.gitBranchSwitch(machine, paneId, switchName.trim());
                setSwitchName("");
                return `switched to ${r.name}`;
              })
            }
          >
            Switch
          </Button>
        </div>
        <MutationFeedback error={switchMut.error} notice={switchMut.notice} />
      </div>
    </SurfaceDetailsSection>
  );
}

function UpstreamBlock({
  machine,
  paneId,
  currentUpstream,
  onChanged,
  io,
}: {
  machine: string;
  paneId: string;
  currentUpstream: string | null;
  onChanged: () => void;
  io: GitSurfaceIo;
}) {
  const [ref, setRef] = useState("");
  const mutations = useGitMutation(onChanged);
  return (
    <SurfaceDetailsSection
      title="Upstream"
      description={currentUpstream !== null ? `current: ${currentUpstream}` : undefined}
    >
      <div className="flex flex-col gap-2">
        <div className="flex flex-wrap items-center gap-1.5">
          <Input
            value={ref}
            onChange={(e) => setRef(e.currentTarget.value)}
            placeholder="e.g. origin/main"
            size="compact"
            font="mono"
            className="w-56"
            aria-label="Upstream ref"
          />
          <Button
            size="xs"
            variant="secondary"
            disabled={mutations.busy || ref.trim() === ""}
            onClick={() =>
              void mutations.run(async () => {
                const r = await io.gitUpstream(machine, paneId, ref.trim());
                setRef("");
                return `upstream set to ${r.upstream}`;
              })
            }
          >
            Set upstream
          </Button>
        </div>
        <MutationFeedback error={mutations.error} notice={mutations.notice} />
      </div>
    </SurfaceDetailsSection>
  );
}

function RemoteSyncBlock({
  machine,
  paneId,
  canList,
  canFetch,
  canPush,
  onChanged,
  io,
}: {
  machine: string;
  paneId: string;
  canList: boolean;
  canFetch: boolean;
  canPush: boolean;
  onChanged: () => void;
  io: GitSurfaceIo;
}) {
  const [remotes, setRemotes] = useState<GitRemoteResult | null>(null);
  const [listError, setListError] = useState<string | null>(null);
  const [listLoading, setListLoading] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [fetchRemote, setFetchRemote] = useState("");
  const [prune, setPrune] = useState(false);
  const [pushRemote, setPushRemote] = useState("");
  const [refspec, setRefspec] = useState("");
  const [setUpstream, setSetUpstream] = useState(false);
  const [forceWithLease, setForceWithLease] = useState(false);

  const loadRemotes = useCallback(() => {
    if (!canList) return;
    // `loaded` doubles as "auto-load attempted" so a failing list does not
    // retry-loop; the Reload button still calls this directly.
    setLoaded(true);
    setListLoading(true);
    setListError(null);
    io.gitRemote(machine, paneId)
      .then((r) => {
        setRemotes(r);
      })
      .catch((err: unknown) => {
        setRemotes(null);
        setListError(gitErrorText(err));
      })
      .finally(() => setListLoading(false));
  }, [canList, machine, paneId, io]);

  // Lazy-load the remote list once the read command is known supported.
  useEffect(() => {
    if (canList && !loaded) loadRemotes();
  }, [canList, loaded, loadRemotes]);

  // Refresh remotes after a successful fetch/push too.
  const afterRemoteOp = useCallback(() => {
    onChanged();
    if (canList) loadRemotes();
  }, [onChanged, canList, loadRemotes]);

  const fetchMut = useGitMutation(afterRemoteOp);
  const pushMut = useGitMutation(afterRemoteOp);

  return (
    <SurfaceDetailsSection
      title="Remotes"
      actions={
        canList ? (
          <Button
            size="icon-xs"
            variant="ghost"
            disabled={listLoading}
            onClick={loadRemotes}
            aria-label="Reload remotes"
          >
            <RefreshIcon refreshing={listLoading} />
          </Button>
        ) : undefined
      }
    >
      <div className="flex flex-col gap-3">
        {canList ? (
          listLoading && remotes === null ? (
            <SurfaceLoadingRows label="Loading remotes" rows={2} />
          ) : listError !== null ? (
            <SurfaceNote tone="error">remotes unavailable: {listError}</SurfaceNote>
          ) : remotes !== null ? (
            remotes.remotes.length === 0 ? (
              <SurfaceEmpty title="No remotes configured" className="py-4" />
            ) : (
              <div className="flex max-h-32 flex-col gap-0.5 overflow-auto">
                {remotes.remotes.map((remote) => (
                  <div
                    key={remote.name}
                    className="flex items-baseline gap-2 rounded-sm px-1.5 py-0.5 text-xs"
                  >
                    <span className="shrink-0 font-mono font-medium">{remote.name}</span>
                    <span className="min-w-0 flex-1 truncate font-mono text-muted-foreground">
                      {remote.url}
                    </span>
                    {remote.push_url !== remote.url ? (
                      <span className="min-w-0 flex-1 truncate font-mono text-2xs text-muted-foreground">
                        push: {remote.push_url}
                      </span>
                    ) : null}
                  </div>
                ))}
              </div>
            )
          ) : null
        ) : null}

        {canFetch ? (
          <div className="flex flex-col gap-1">
            <div className="flex flex-wrap items-center gap-1.5">
              <Input
                value={fetchRemote}
                onChange={(e) => setFetchRemote(e.currentTarget.value)}
                placeholder="remote (default)"
                size="compact"
                font="mono"
                className="w-40"
                aria-label="Fetch remote"
              />
              <div className="flex items-center gap-1.5">
                <Switch
                  size="sm"
                  checked={prune}
                  onCheckedChange={(checked) => setPrune(checked === true)}
                  aria-label="Prune deleted remote branches"
                />
                <Label className="cursor-pointer">prune</Label>
              </div>
              <Button
                size="xs"
                variant="secondary"
                disabled={fetchMut.busy}
                onClick={() =>
                  void fetchMut.run(async () => {
                    await io.gitFetch(machine, paneId, {
                      remote: fetchRemote.trim() === "" ? undefined : fetchRemote.trim(),
                      prune,
                    });
                    return "fetch completed";
                  })
                }
              >
                {fetchMut.busy ? "Fetching…" : "Fetch"}
              </Button>
            </div>
            <MutationFeedback error={fetchMut.error} notice={fetchMut.notice} />
          </div>
        ) : null}

        {canPush ? (
          <div className="flex flex-col gap-1">
            <div className="flex flex-wrap items-center gap-1.5">
              <Input
                value={pushRemote}
                onChange={(e) => setPushRemote(e.currentTarget.value)}
                placeholder="remote (default)"
                size="compact"
                font="mono"
                className="w-32"
                aria-label="Push remote"
              />
              <Input
                value={refspec}
                onChange={(e) => setRefspec(e.currentTarget.value)}
                placeholder="refspec (optional)"
                size="compact"
                font="mono"
                className="w-44"
                aria-label="Push refspec"
              />
              <Button
                size="xs"
                variant="secondary"
                disabled={pushMut.busy}
                onClick={() =>
                  void pushMut.run(async () => {
                    await io.gitPush(machine, paneId, {
                      remote: pushRemote.trim() === "" ? undefined : pushRemote.trim(),
                      refspec: refspec.trim() === "" ? undefined : refspec.trim(),
                      setUpstream,
                      forceWithLease,
                    });
                    return "push completed";
                  })
                }
              >
                {pushMut.busy ? "Pushing…" : "Push"}
              </Button>
            </div>
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
              <div className="flex items-center gap-1.5">
                <Switch
                  size="sm"
                  checked={setUpstream}
                  onCheckedChange={(checked) => setSetUpstream(checked === true)}
                  aria-label="Set upstream on push"
                />
                <Label className="cursor-pointer">set upstream</Label>
              </div>
              <div className="flex items-center gap-1.5">
                <Switch
                  size="sm"
                  checked={forceWithLease}
                  onCheckedChange={(checked) => setForceWithLease(checked === true)}
                  aria-label="Force push with lease"
                />
                <Label className="cursor-pointer">force with lease</Label>
              </div>
            </div>
            <MutationFeedback error={pushMut.error} notice={pushMut.notice} />
          </div>
        ) : null}
      </div>
    </SurfaceDetailsSection>
  );
}

function SyncSection({
  machine,
  paneId,
  state,
  cap,
  onChanged,
  io,
}: {
  machine: string;
  paneId: string;
  state: GitStatusState;
  cap: GitCapability | null | undefined;
  onChanged: () => void;
  io: GitSurfaceIo;
}) {
  const branchSupported = supportsMutation(cap, "branch");
  const upstreamSupported = supportsMutation(cap, "upstream");
  const remoteSupported = supports(cap, "remote");
  const fetchSupported = supportsMutation(cap, "fetch");
  const pushSupported = supportsMutation(cap, "push");
  const currentBranch = state.kind === "ready" ? state.status.branch.name : null;
  const currentUpstream = state.kind === "ready" ? state.status.branch.upstream : null;

  if (cap === null) return <SurfaceNote>git plugin unavailable</SurfaceNote>;

  const blocks: { key: string; supported: boolean | null; node: React.ReactNode }[] = [
    {
      key: "branch",
      supported: branchSupported,
      node: (
        <BranchBlock
          machine={machine}
          paneId={paneId}
          currentBranch={currentBranch}
          onChanged={onChanged}
          io={io}
        />
      ),
    },
    {
      key: "upstream",
      supported: upstreamSupported,
      node: (
        <UpstreamBlock
          machine={machine}
          paneId={paneId}
          currentUpstream={currentUpstream}
          onChanged={onChanged}
          io={io}
        />
      ),
    },
    {
      key: "remotes",
      supported:
        remoteSupported === true || fetchSupported === true || pushSupported === true
          ? true
          : remoteSupported === null || fetchSupported === null || pushSupported === null
            ? null
            : false,
      node: (
        <RemoteSyncBlock
          machine={machine}
          paneId={paneId}
          canList={remoteSupported === true}
          canFetch={fetchSupported === true}
          canPush={pushSupported === true}
          onChanged={onChanged}
          io={io}
        />
      ),
    },
  ];

  return (
    <div className="flex max-w-2xl flex-col gap-4">
      {blocks.map((block) =>
        block.supported === null ? (
          <SurfaceNote key={block.key}>checking plugin capabilities…</SurfaceNote>
        ) : block.supported === false ? (
          <SurfaceNote key={block.key}>{UNSUPPORTED_TEXT}</SurfaceNote>
        ) : (
          <div key={block.key}>{block.node}</div>
        ),
      )}
    </div>
  );
}

/* ------------------------------- Forge (pr) ---------------------------- */

/**
 * Forge surface (issue #229): `pr status|list|view|create` via the host's
 * `gh` CLI. Reads gate on `commands`, `pr create` on
 * `mutation_commands` (the plugin lists `pr` in both). `gh_missing` /
 * `gh_error` surface as classified reasons; `pr: null` on status is the
 * normal "no open PR" state. `--repo owner/name` is an optional override
 * applied to every call (a ref mirrors state into the stable callbacks).
 */
const PR_LIST_STATES = ["open", "closed", "merged", "all"] as const;
type PrListState = (typeof PR_LIST_STATES)[number];

function prBadge(state: string, isDraft: boolean) {
  return (
    <>
      {isDraft ? (
        <StatusBadge size="sm" status="neutral">
          draft
        </StatusBadge>
      ) : null}
      {state !== "" ? (
        <StatusBadge size="sm" status={state === "OPEN" ? "info" : "neutral"}>
          {state.toLowerCase()}
        </StatusBadge>
      ) : null}
    </>
  );
}

function PrSummaryRow({
  pr,
  selected,
  onSelect,
}: {
  pr: GitPrView | { number: number; title: string; state: string; isDraft: boolean; author: { login: string | null }; headRefName: string; baseRefName: string; updatedAt: string | null };
  selected: boolean;
  onSelect: () => void;
}) {
  return (
    // oxlint-disable-next-line herdr-t3/no-raw-control -- composite row selection, same pattern as file rows
    <button
      type="button"
      onClick={onSelect}
      className={`flex w-full min-w-0 items-center gap-1.5 rounded-sm px-1.5 py-1 text-left text-xs outline-none hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring ${
        selected ? "bg-accent" : ""
      }`}
    >
      <span className="shrink-0 font-mono text-2xs text-muted-foreground">
        #{pr.number}
      </span>
      <span className="min-w-0 flex-1 truncate">{pr.title}</span>
      <span className="flex shrink-0 items-center gap-1">{prBadge(pr.state, pr.isDraft)}</span>
      <span className="shrink-0 font-mono text-2xs text-muted-foreground">
        {pr.headRefName}→{pr.baseRefName}
      </span>
    </button>
  );
}

function PrViewDetail({ view }: { view: GitPrView }) {
  return (
    <div className="flex max-h-96 flex-col gap-2 overflow-auto pr-1">
      <div className="flex flex-wrap items-center gap-1.5">
        <span className="font-mono text-xs font-medium">#{view.number}</span>
        <span className="min-w-0 flex-1 truncate text-xs font-medium">{view.title}</span>
        {prBadge(view.state, view.isDraft)}
      </div>
      <div className="flex flex-wrap gap-x-3 gap-y-1 text-2xs text-muted-foreground">
        {view.author.login !== null ? <span>@{view.author.login}</span> : null}
        <span className="font-mono">
          {view.headRefName} → {view.baseRefName}
        </span>
        {view.additions !== null || view.deletions !== null ? (
          <span className="font-mono">
            +{view.additions ?? 0} −{view.deletions ?? 0}
            {view.changedFiles !== null ? ` · ${view.changedFiles} files` : ""}
          </span>
        ) : null}
        {view.mergeable !== null ? <span>mergeable: {view.mergeable}</span> : null}
        {view.mergeStateStatus !== null ? <span>{view.mergeStateStatus}</span> : null}
        {view.reviewDecision !== null ? <span>review: {view.reviewDecision}</span> : null}
      </div>
      {view.url !== "" ? (
        <Tooltip>
          <TooltipTrigger
            render={<div className="truncate font-mono text-2xs text-muted-foreground" />}
          >
            {view.url}
          </TooltipTrigger>
          <TooltipPopup side="bottom" className="max-w-96 break-all">
            {view.url}
          </TooltipPopup>
        </Tooltip>
      ) : null}
      {view.body.trim() !== "" ? (
        <pre className="max-h-48 overflow-auto rounded-md border border-border bg-muted/40 p-2 font-mono text-2xs whitespace-pre-wrap break-words">
          {view.body}
        </pre>
      ) : null}
      {view.bodyTruncated ? (
        <SurfaceNote>body truncated at 8000 chars</SurfaceNote>
      ) : null}
      {view.checks.length > 0 || view.checksTruncated ? (
        <div className="flex flex-col gap-0.5">
          <SurfaceGroupHeader title="Checks" />
          {view.checksTruncated ? (
            <SurfaceNote>check list truncated</SurfaceNote>
          ) : null}
          {view.checks.map((check, i) => (
            <div key={`${check.name ?? ""}-${i}`} className="flex items-baseline gap-1.5 px-1 text-2xs">
              <span className="min-w-0 flex-1 truncate">{check.name ?? "check"}</span>
              <span className="shrink-0 font-mono text-muted-foreground">
                {check.conclusion ?? check.status ?? ""}
              </span>
            </div>
          ))}
        </div>
      ) : null}
      {view.reviews.length > 0 ? (
        <div className="flex flex-col gap-0.5">
          <SurfaceGroupHeader title="Reviews" count={view.reviews.length} />
          {view.reviews.map((review, i) => (
            <div key={`${review.author ?? ""}-${i}`} className="flex items-baseline gap-1.5 px-1 text-2xs">
              <span className="shrink-0">{review.author ?? "unknown"}</span>
              <span className="shrink-0 font-mono text-muted-foreground">{review.state ?? ""}</span>
              <span className="min-w-0 flex-1 truncate text-muted-foreground">
                {relativeTime(review.submittedAt)}
              </span>
            </div>
          ))}
        </div>
      ) : null}
    </div>
  );
}

function ForgeSection({
  machine,
  paneId,
  cap,
  refreshKey,
  onChanged,
  io,
}: {
  machine: string;
  paneId: string;
  cap: GitCapability | null | undefined;
  refreshKey: number;
  onChanged: () => void;
  io: GitSurfaceIo;
}) {
  const readSupported = supports(cap, "pr");
  const createSupported = supportsMutation(cap, "pr");
  const forgeError = (e: unknown) => gitErrorText(e, classifyForgeError);

  const repoRef = useRef("");
  const [repoInput, setRepoInput] = useState("");
  const setRepo = (value: string) => {
    repoRef.current = value;
    setRepoInput(value);
  };
  const repoArg = () => {
    const repo = repoRef.current.trim();
    return repo === "" ? undefined : repo;
  };

  const [status, setStatus] = useState<GitPrStatusResult | null>(null);
  const [statusError, setStatusError] = useState<string | null>(null);
  const [statusLoading, setStatusLoading] = useState(false);
  const [statusLoaded, setStatusLoaded] = useState(false);

  const [listState, setListState] = useState<PrListState>("open");
  const headRef = useRef("");
  const [headFilter, setHeadFilter] = useState("");
  const setHeadQuery = (value: string) => {
    headRef.current = value;
    setHeadFilter(value);
  };
  const [list, setList] = useState<GitPrListResult | null>(null);
  const [listError, setListError] = useState<string | null>(null);
  const [listLoading, setListLoading] = useState(false);
  const [listLoaded, setListLoaded] = useState(false);

  const [selected, setSelected] = useState<number | null>(null);
  const [view, setView] = useState<GitPrViewResult | null>(null);
  const [viewError, setViewError] = useState<string | null>(null);
  const [viewLoading, setViewLoading] = useState(false);

  const loadStatus = useCallback(() => {
    setStatusLoading(true);
    setStatusError(null);
    io.fetchGitPrStatus(machine, paneId, { repo: repoArg() })
      .then((r) => {
        setStatus(r);
        setStatusLoaded(true);
      })
      .catch((err: unknown) => {
        setStatus(null);
        setStatusLoaded(true);
        setStatusError(forgeError(err));
      })
      .finally(() => setStatusLoading(false));
    // repoArg reads the ref — repo edits do not retrigger loads.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [machine, paneId, io]);

  const loadList = useCallback(() => {
    setListLoading(true);
    setListError(null);
    io.fetchGitPrList(machine, paneId, {
      state: listState,
      head: headRef.current.trim() === "" ? undefined : headRef.current.trim(),
      repo: repoArg(),
    })
      .then((r) => {
        setList(r);
        setListLoaded(true);
      })
      .catch((err: unknown) => {
        setList(null);
        setListLoaded(true);
        setListError(forgeError(err));
      })
      .finally(() => setListLoading(false));
    // headFilter/repoArg read refs — text edits do not retrigger loads;
    // Enter or Reload applies the head filter.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [machine, paneId, listState, io]);

  const loadView = useCallback(
    (number: number) => {
      setViewLoading(true);
      setViewError(null);
      io.fetchGitPrView(machine, paneId, number, { repo: repoArg() })
        .then(setView)
        .catch((err: unknown) => {
          setView(null);
          setViewError(forgeError(err));
        })
        .finally(() => setViewLoading(false));
      // repoArg reads a ref — repo edits do not retrigger view loads.
      // eslint-disable-next-line react-hooks/exhaustive-deps -- repoArg is ref-backed
    },
    [machine, paneId, io],
  );

  const loadAll = useCallback(() => {
    loadStatus();
    loadList();
  }, [loadStatus, loadList]);

  useEffect(() => {
    if (readSupported === true) loadAll();
  }, [readSupported, loadAll, refreshKey]);

  const afterMutation = useCallback(() => {
    onChanged();
    loadStatus();
    loadList();
    if (selected !== null) loadView(selected);
  }, [onChanged, loadStatus, loadList, loadView, selected]);

  const createMut = useGitMutation(afterMutation);
  const [showCreate, setShowCreate] = useState(false);
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [draft, setDraft] = useState(false);
  const [base, setBase] = useState("");
  const [head, setHead] = useState("");

  if (cap === null || readSupported === null || readSupported === false) {
    return <CapabilityGate cap={cap} supported={readSupported} />;
  }

  return (
    <div className="grid gap-4 sm:grid-cols-2">
      <div className="flex min-w-0 flex-col gap-4">
        <SurfaceDetailsSection
          title="Current branch"
          actions={
            <Button
              size="icon-xs"
              variant="ghost"
              disabled={statusLoading}
              onClick={loadStatus}
              aria-label="Refresh branch status"
            >
              <RefreshIcon refreshing={statusLoading} />
            </Button>
          }
        >
          {!statusLoaded && statusLoading ? (
            <SurfaceLoadingRows label="Loading branch status" rows={2} />
          ) : statusError !== null ? (
            <SurfaceNote tone="error">status unavailable: {statusError}</SurfaceNote>
          ) : status !== null ? (
            <div className="flex flex-col gap-1 text-xs">
              <div className="flex items-center gap-1.5">
                <span className="font-mono">{status.branch}</span>
                {status.detached ? (
                  <StatusBadge size="sm" status="neutral">
                    detached
                  </StatusBadge>
                ) : null}
                {status.repo !== null ? (
                  <span className="font-mono text-2xs text-muted-foreground">{status.repo}</span>
                ) : null}
              </div>
              {status.pr !== null ? (
                <div className="flex items-center gap-1.5">
                  <span className="font-mono text-2xs text-muted-foreground">
                    #{status.pr.number}
                  </span>
                  <span className="min-w-0 flex-1 truncate">{status.pr.title}</span>
                  {prBadge(status.pr.state, status.pr.isDraft)}
                  <Button
                    size="xs"
                    variant="ghost"
                    onClick={() => {
                      setSelected(status.pr!.number);
                      loadView(status.pr!.number);
                    }}
                  >
                    View
                  </Button>
                </div>
              ) : (
                <SurfaceNote>no open PR for this branch</SurfaceNote>
              )}
            </div>
          ) : null}
        </SurfaceDetailsSection>

        <SurfaceDetailsSection
          title="Pull requests"
          count={list?.prs.length}
          actions={
            <Button
              size="icon-xs"
              variant="ghost"
              disabled={listLoading}
              onClick={loadList}
              aria-label="Reload pull requests"
            >
              <RefreshIcon refreshing={listLoading} />
            </Button>
          }
        >
          <div className="flex flex-col gap-2">
            <div className="flex flex-wrap items-center gap-1.5">
              <Select
                value={listState}
                onValueChange={(v) => {
                  if (v !== null) setListState(v as PrListState);
                }}
              >
                <SelectTrigger className="w-24" aria-label="PR state filter">
                  <SelectValue>{listState}</SelectValue>
                </SelectTrigger>
                <SelectContent>
                  {PR_LIST_STATES.map((s) => (
                    <SelectItem key={s} value={s}>
                      {s}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <Input
                value={headFilter}
                onChange={(e) => setHeadQuery(e.currentTarget.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") loadList();
                }}
                placeholder="head branch (optional)"
                size="compact"
                font="mono"
                className="w-40"
                aria-label="Filter by head branch"
              />
            </div>
            <Input
              value={repoInput}
              onChange={(e) => setRepo(e.currentTarget.value)}
              placeholder="repo override owner/name (optional)"
              size="compact"
              font="mono"
              aria-label="Forge repo override"
            />
            {!listLoaded && listLoading ? (
              <SurfaceLoadingRows label="Loading pull requests" rows={4} />
            ) : listError !== null ? (
              <SurfaceNote tone="error">list unavailable: {listError}</SurfaceNote>
            ) : list !== null ? (
              list.prs.length === 0 ? (
                <SurfaceEmpty title="No pull requests" className="py-4" />
              ) : (
                <div className="flex max-h-56 flex-col gap-0.5 overflow-auto">
                  {list.prs.map((pr) => (
                    <PrSummaryRow
                      key={pr.number}
                      pr={pr}
                      selected={selected === pr.number}
                      onSelect={() => {
                        setSelected(pr.number);
                        loadView(pr.number);
                      }}
                    />
                  ))}
                </div>
              )
            ) : null}
          </div>
        </SurfaceDetailsSection>

        {createSupported === true ? (
          <SurfaceDetailsSection
            title="New pull request"
            actions={
              <Button
                size="icon-xs"
                variant="ghost"
                onClick={() => setShowCreate((v) => !v)}
                aria-label={showCreate ? "Hide new pull request form" : "Show new pull request form"}
                title={showCreate ? "Hide form" : "Show form"}
              >
                {showCreate ? <ChevronUpIcon /> : <ChevronDownIcon />}
              </Button>
            }
          >
            {showCreate ? (
              <div className="flex flex-col gap-2">
                <Input
                  value={title}
                  onChange={(e) => setTitle(e.currentTarget.value)}
                  placeholder="Title (required)"
                  size="compact"
                  aria-label="Pull request title"
                />
                <Textarea
                  value={body}
                  onChange={(e) => setBody(e.currentTarget.value)}
                  placeholder="Body (optional)"
                  aria-label="Pull request body"
                  className="min-h-16"
                />
                <div className="flex flex-wrap items-center gap-1.5">
                  <Input
                    value={base}
                    onChange={(e) => setBase(e.currentTarget.value)}
                    placeholder="base branch"
                    size="compact"
                    font="mono"
                    className="w-32"
                    aria-label="Base branch"
                  />
                  <Input
                    value={head}
                    onChange={(e) => setHead(e.currentTarget.value)}
                    placeholder="head branch"
                    size="compact"
                    font="mono"
                    className="w-32"
                    aria-label="Head branch"
                  />
                  <div className="flex items-center gap-1.5">
                    <Switch
                      size="sm"
                      checked={draft}
                      onCheckedChange={(checked) => setDraft(checked === true)}
                      aria-label="Draft pull request"
                    />
                    <Label className="cursor-pointer">draft</Label>
                  </div>
                  <Button
                    size="xs"
                    variant="secondary"
                    className="ml-auto"
                    disabled={createMut.busy || title.trim() === ""}
                    onClick={() =>
                      void createMut.run(async () => {
                        const r = await io.gitPrCreate(machine, paneId, {
                          title: title.trim(),
                          body: body === "" ? undefined : body,
                          draft,
                          base: base.trim() === "" ? undefined : base.trim(),
                          head: head.trim() === "" ? undefined : head.trim(),
                          repo: repoArg(),
                        });
                        setTitle("");
                        setBody("");
                        setBase("");
                        setHead("");
                        setDraft(false);
                        return `created ${r.number !== null ? `#${r.number} ` : ""}${r.url}`;
                      })
                    }
                  >
                    {createMut.busy ? "Creating…" : "Create PR"}
                  </Button>
                </div>
                <MutationFeedback error={createMut.error} notice={createMut.notice} />
              </div>
            ) : null}
          </SurfaceDetailsSection>
        ) : createSupported === null ? null : (
          <SurfaceNote>{UNSUPPORTED_TEXT} (pr create)</SurfaceNote>
        )}
      </div>

      <div className="flex min-w-0 flex-col gap-4 max-sm:border-t max-sm:border-border/60 max-sm:pt-4">
        <SurfaceDetailsSection
          title={selected !== null ? `PR #${selected}` : "Pull request"}
        >
        {selected === null ? (
          <SurfaceEmpty title="Select a pull request to view it" className="py-4" />
        ) : viewLoading && view === null ? (
          <SurfaceLoadingRows label="Loading pull request" rows={4} />
        ) : viewError !== null ? (
          <SurfaceNote tone="error">view unavailable: {viewError}</SurfaceNote>
        ) : view !== null && view.pr.number === selected ? (
          <PrViewDetail view={view.pr} />
        ) : null}
        </SurfaceDetailsSection>
      </div>
    </div>
  );
}

/* -------------------------------- dialog ------------------------------- */

export type Section = "changes" | "commit" | "history" | "compare" | "sync" | "pr";

const SECTIONS: { id: Section; label: string }[] = [
  { id: "changes", label: "Changes" },
  { id: "commit", label: "Commit" },
  { id: "history", label: "History" },
  { id: "compare", label: "Compare" },
  { id: "sync", label: "Sync" },
  { id: "pr", label: "PRs" },
];

/**
 * Source Control surface (issues #220/#227/#228/#229, ADR-0011/ADR-0012):
 * git status, files/diff, log and compare reads plus explicit-only
 * mutations (stage/unstage/commit/branch/upstream/fetch/push, `remote`
 * list) and the forge `pr` surface (status/list/view/create via the
 * host's `gh`) for the focused pane, served by the host's `rebuildup.git`
 * plugin (`herdr-plugins.git/v1` pinned at d057830). Each section
 * lazy-loads and gates on the host's advertised `capability.commands` /
 * `mutation_commands`; Stage-1 plugins simply hide the mutation
 * controls — nothing here pretends they exist.
 *
 * Issue #409: re-composed on the #407 conformance baseline — T3
 * `ThreadDetailsSection`/`DiffPanel` section + empty/loading treatments,
 * `ToggleGroup` segmented section switcher, `Surface*` primitives for
 * every empty/loading/error state.
 *
 * Issue #939: split into `GitSurfaceView` (prop-driven shell) +
 * `GitSurface` (live container binding `useGitStatus`/`gitCapability` +
 * `REAL_GIT_IO`) + `GitSurfaceFixture` (story fixture with a canned
 * `GitSurfaceIo`). All plugin I/O flows through `GitSurfaceIo` so the
 * fixture exercises the real section components and every
 * loading/error/empty/mutation branch — nothing is stubbed at the
 * render layer.
 */

/**
 * Presentational shell shared by the product container and the story
 * fixture: intro line, Repository status section + refresh, the
 * segmented section switcher and the active section's content. All
 * data arrives via props; `sectionContent` is composed by the caller
 * (live sections in `GitSurface`, fixture-io sections in
 * `GitSurfaceFixture`).
 */
export function GitSurfaceView({
  paneId,
  status,
  refreshing,
  section,
  onSectionChange,
  onRefresh,
  sectionContent,
}: {
  paneId: string | null;
  status: GitStatusState;
  refreshing: boolean;
  section: Section;
  onSectionChange: (next: Section) => void;
  onRefresh: () => void;
  sectionContent: ReactNode;
}) {
  // Every section reads the same repository: when status already failed
  // (plugin unavailable, not a repo, bare repo, …) the tabs would only
  // re-report the same failure — disable them instead of offering
  // enabled-but-unavailable actions (issue #417 Windows leg).
  const sectionsDisabled =
    status.kind === "unavailable" || status.kind === "repo_error";

  return (
    <div className="flex h-full min-h-0 flex-col">
      <DialogPanel scrollAreaClassName="min-h-0 flex-1">
        <p className="text-xs text-muted-foreground">
          Git status and history for {paneId ?? "this pane"} via the host's git
          plugin.
        </p>
        {paneId !== null ? (
          <>
            <SurfaceDetailsSection
              title="Repository"
              actions={
                <Button
                  size="icon-xs"
                  variant="ghost"
                  aria-label="Refresh git status"
                  onClick={onRefresh}
                >
                  <RefreshIcon refreshing={refreshing || status.kind === "loading"} />
                </Button>
              }
            >
              <StatusBody state={status} />
            </SurfaceDetailsSection>
            <ToggleGroup
              variant="segmented"
              value={[section]}
              onValueChange={(value) => {
                const next = value[0];
                if (
                  next === "changes" ||
                  next === "commit" ||
                  next === "history" ||
                  next === "compare" ||
                  next === "sync" ||
                  next === "pr"
                ) {
                  onSectionChange(next);
                }
              }}
              aria-label="Git surface sections"
            >
              {SECTIONS.map((s) => (
                <Toggle key={s.id} value={s.id} disabled={sectionsDisabled}>
                  {s.label}
                </Toggle>
              ))}
            </ToggleGroup>
            {/* Sections re-report the same repo/plugin failure the status
                line already shows — skip them while status is broken so the
                error does not render twice (issue #480 z5). */}
            {!sectionsDisabled ? sectionContent : null}
          </>
        ) : (
          <SurfaceEmpty
            title="No pane selected"
            description="The pane this surface was opened for is closed — close the tab and reopen Source Control from another pane."
          />
        )}
      </DialogPanel>
    </div>
  );
}

export function GitSurface({
  pane,
  machine,
}: {
  pane: PaneInfo | null;
  machine: string;
}) {
  const paneId = pane?.pane_id ?? null;
  const [refreshKey, setRefreshKey] = useState(0);
  const [section, setSection] = useState<Section>("changes");
  const [cap, setCap] = useState<GitCapability | null | undefined>(undefined);
  const status = useGitStatus(machine, paneId, { refreshKey });

  useEffect(() => {
    let cancelled = false;
    setCap(undefined);
    gitCapability(machine).then((next) => {
      if (!cancelled) setCap(next);
    });
    return () => {
      cancelled = true;
    };
  }, [machine]);

  const onChanged = useCallback(() => setRefreshKey((k) => k + 1), []);
  const io = REAL_GIT_IO;

  const sectionContent = (
    <div>
      {section === "changes" ? (
        <ChangesSection
          machine={machine}
          paneId={paneId ?? ""}
          refreshKey={refreshKey}
          cap={cap}
          onChanged={onChanged}
          io={io}
        />
      ) : null}
      {section === "commit" ? (
        <CommitSection
          machine={machine}
          paneId={paneId ?? ""}
          cap={cap}
          onChanged={onChanged}
          io={io}
        />
      ) : null}
      {section === "history" ? (
        <HistorySection
          machine={machine}
          paneId={paneId ?? ""}
          refreshKey={refreshKey}
          cap={cap}
          io={io}
        />
      ) : null}
      {section === "compare" ? (
        <CompareSection
          machine={machine}
          paneId={paneId ?? ""}
          refreshKey={refreshKey}
          cap={cap}
          io={io}
        />
      ) : null}
      {section === "sync" ? (
        <SyncSection
          machine={machine}
          paneId={paneId ?? ""}
          state={status}
          cap={cap}
          onChanged={onChanged}
          io={io}
        />
      ) : null}
      {section === "pr" ? (
        <ForgeSection
          machine={machine}
          paneId={paneId ?? ""}
          cap={cap}
          refreshKey={refreshKey}
          onChanged={onChanged}
          io={io}
        />
      ) : null}
    </div>
  );

  return (
    <GitSurfaceView
      paneId={paneId}
      status={status}
      refreshing={status.kind === "loading"}
      section={section}
      onSectionChange={setSection}
      onRefresh={() => setRefreshKey((k) => k + 1)}
      sectionContent={sectionContent}
    />
  );
}

/* ------------------------------ fixture -------------------------------- */

/** One canned plugin-call outcome for the fixture `io` bag. `pending`
 * never settles (real loading branch); `error` rejects with a coded
 * plugin error so `classifyGitError`/`classifyForgeError` run for real. */
export interface GitFixtureCall<T = Record<string, unknown>> {
  result?: T;
  error?: { code: string; detail?: string };
  pending?: boolean;
}

/** Serializable `GitSurfaceIo` — fetches carry their result types;
 * mutations accept a partial record merged over the mutation base. */
export interface GitSurfaceIoFixture {
  diff?: GitFixtureCall<GitDiffResult>;
  files?: GitFixtureCall<GitFilesResult>;
  log?: GitFixtureCall<GitLogResult>;
  compare?: GitFixtureCall<GitCompareResult>;
  prStatus?: GitFixtureCall<GitPrStatusResult>;
  prList?: GitFixtureCall<GitPrListResult>;
  prView?: GitFixtureCall<GitPrViewResult>;
  remote?: GitFixtureCall<GitRemoteResult>;
  stage?: GitFixtureCall;
  unstage?: GitFixtureCall;
  commit?: GitFixtureCall;
  branchCreate?: GitFixtureCall;
  branchSwitch?: GitFixtureCall;
  upstream?: GitFixtureCall;
  fetch?: GitFixtureCall;
  push?: GitFixtureCall;
  prCreate?: GitFixtureCall;
}

/** Serializable capability fixture — `commands`/`mutationCommands` are
 * Sets in the domain model; the fixture accepts arrays and normalizes. */
export interface GitCapabilityFixture {
  contractOk?: boolean;
  contract?: string;
  commands?: string[];
  mutationCommands?: string[];
  readOnly?: boolean;
}

export interface GitSurfaceFixtureProps {
  /** `null` mounts the "No pane selected" branch; default `"pane-1"`. */
  paneId?: string | null;
  status?: GitStatusState;
  /** `undefined` (absent) = still probing, `null` = plugin unavailable. */
  cap?: GitCapabilityFixture | null;
  refreshing?: boolean;
  section?: Section;
  io?: GitSurfaceIoFixture;
}

const FIXTURE_COMMANDS = ["files", "log", "compare", "remote", "pr"];
const FIXTURE_MUTATIONS = [
  "stage",
  "unstage",
  "commit",
  "branch",
  "upstream",
  "fetch",
  "push",
  "pr",
];

function capFromFixture(fix: GitCapabilityFixture): GitCapability {
  return {
    contractOk: fix.contractOk ?? true,
    contract: fix.contract ?? "herdr-plugins.git/v1",
    commands: new Set(fix.commands ?? FIXTURE_COMMANDS),
    mutationCommands: new Set(fix.mutationCommands ?? FIXTURE_MUTATIONS),
    readOnly: fix.readOnly ?? false,
  };
}

function defaultStatusReport(paneId: string): GitStatusReport {
  return {
    pane_id: paneId,
    generated_at: null,
    repo: {
      root: "/repo/hoxay",
      git_dir: "/repo/hoxay/.git",
      git_common_dir: "/repo/hoxay/.git",
      bare: false,
    },
    branch: {
      name: "main",
      detached: false,
      upstream: "origin/main",
      ahead: 2,
      behind: 0,
    },
    changes: { staged: 1, unstaged: 2, untracked: 1, conflicted: 0 },
    warnings: [],
  };
}

const EMPTY_DIFF: GitDiffResult = {
  format: "patch",
  field: "output",
  text: "",
  staged: false,
  truncated: false,
  bytes: 0,
};
const EMPTY_FILES: GitFilesResult = {
  files: [],
  pathspec: [],
  repo_root: null,
  generated_at: null,
};
const EMPTY_LOG: GitLogResult = {
  commits: [],
  has_more: false,
  limit: null,
  skip: null,
  repo_root: null,
  generated_at: null,
};
const EMPTY_COMPARE: GitCompareResult = {
  base: null,
  head: null,
  merge_base: null,
  ahead: null,
  behind: null,
  files: [],
  stat: null,
  patch: null,
  patch_truncated: false,
  patch_bytes: null,
  repo_root: null,
  generated_at: null,
};
const EMPTY_PR_VIEW: GitPrView = {
  number: 0,
  title: "",
  state: "OPEN",
  isDraft: false,
  author: { login: null },
  headRefName: "",
  baseRefName: "",
  mergeable: null,
  mergeStateStatus: null,
  reviewDecision: null,
  url: "",
  body: "",
  bodyTruncated: false,
  additions: null,
  deletions: null,
  changedFiles: null,
  createdAt: null,
  updatedAt: null,
  checks: [],
  checksTruncated: false,
  reviews: [],
};

function prBase(paneId: string) {
  return { pane_id: paneId, repo_root: null, repo: null, generated_at: null };
}

function fixtureError(spec: { code: string; detail?: string }): Error & { code: string } {
  const err = new Error(spec.detail ?? spec.code) as Error & { code: string };
  err.code = spec.code;
  return err;
}

function call<T>(spec: GitFixtureCall<T> | undefined, fallback: () => T): () => Promise<T> {
  return () => {
    if (spec?.pending === true) return new Promise<T>(() => {});
    if (spec?.error !== undefined) return Promise.reject(fixtureError(spec.error));
    return Promise.resolve(spec?.result ?? fallback());
  };
}

/** Mutation specs merge caller fields over the contract base so a
 * manifest only needs the fields the surface reads (`sha`, `name`, …). */
function mutation<T>(
  paneId: string,
  command: string,
  spec: GitFixtureCall | undefined,
  extra: Record<string, unknown> = {},
): () => Promise<T> {
  return () => {
    if (spec?.pending === true) return new Promise<T>(() => {});
    if (spec?.error !== undefined) return Promise.reject(fixtureError(spec.error));
    return Promise.resolve({
      pane_id: paneId,
      repo_root: null,
      command,
      ...extra,
      ...(spec?.result ?? {}),
    } as T);
  };
}

function fixtureIo(paneId: string, spec: GitSurfaceIoFixture = {}): GitSurfaceIo {
  return {
    fetchGitDiff: call(spec.diff, () => EMPTY_DIFF),
    fetchGitFiles: call(spec.files, () => EMPTY_FILES),
    fetchGitLog: call(spec.log, () => EMPTY_LOG),
    fetchGitCompare: call(spec.compare, () => EMPTY_COMPARE),
    fetchGitPrStatus: call(spec.prStatus, () => ({
      ...prBase(paneId),
      action: "status",
      branch: "main",
      detached: false,
      pr: null,
    })),
    fetchGitPrList: call(spec.prList, () => ({ ...prBase(paneId), action: "list", prs: [] })),
    fetchGitPrView: call(spec.prView, () => ({
      ...prBase(paneId),
      action: "view",
      pr: EMPTY_PR_VIEW,
    })),
    gitStage: mutation<GitStageResult>(paneId, "stage", spec.stage, {
      all: false,
      paths: [],
      output: "",
    }),
    gitUnstage: mutation<GitStageResult>(paneId, "unstage", spec.unstage, {
      all: false,
      paths: [],
      output: "",
    }),
    gitCommit: mutation<GitCommitResult>(paneId, "commit", spec.commit, {
      sha: "",
      summary: "",
    }),
    gitBranchCreate: mutation<GitBranchResult>(paneId, "branch", spec.branchCreate, {
      action: "create",
      name: "",
      output: "",
    }),
    gitBranchSwitch: mutation<GitBranchResult>(paneId, "branch", spec.branchSwitch, {
      action: "switch",
      name: "",
      output: "",
    }),
    gitUpstream: mutation<GitUpstreamResult>(paneId, "upstream", spec.upstream, {
      upstream: "",
      output: "",
    }),
    gitRemote: call(spec.remote, () => ({ pane_id: paneId, repo_root: null, remotes: [] })),
    gitFetch: mutation<GitFetchResult>(paneId, "fetch", spec.fetch, {
      remote: null,
      prune: false,
      output: "",
    }),
    gitPush: mutation<GitPushResult>(paneId, "push", spec.push, {
      remote: null,
      refspec: null,
      set_upstream: false,
      force_with_lease: false,
      output: "",
    }),
    gitPrCreate: mutation<GitPrCreateResult>(paneId, "pr", spec.prCreate, {
      action: "create",
      url: "",
      number: null,
    }),
  };
}

/**
 * Fixture wrapper — mounts `GitSurfaceView` with prop-driven status /
 * capability / section state and a fixture `GitSurfaceIo`, so every
 * branch (probing, unavailable, repo error, per-section loading /
 * error / empty / ready, and mutation flows) renders the real view
 * tree without `plugin_call`. Local section/refresh state mirrors the
 * product container.
 */
export function GitSurfaceFixture({
  paneId: paneIdProp = "pane-1",
  status: statusProp,
  cap,
  refreshing = false,
  section: sectionProp = "changes",
  io: ioSpec,
}: GitSurfaceFixtureProps) {
  const paneId = paneIdProp;
  const capability = cap === undefined ? undefined : cap === null ? null : capFromFixture(cap);
  const status: GitStatusState =
    statusProp ??
    (paneId === null
      ? { kind: "loading" }
      : { kind: "ready", status: defaultStatusReport(paneId) });

  const [refreshKey, setRefreshKey] = useState(0);
  const [section, setSection] = useState<Section>(sectionProp);
  const onChanged = useCallback(() => setRefreshKey((k) => k + 1), []);
  const io = useMemo(() => fixtureIo(paneId ?? "pane-1", ioSpec), [paneId, ioSpec]);
  const machine = "fixture";

  const sectionContent = (
    <div>
      {section === "changes" ? (
        <ChangesSection
          machine={machine}
          paneId={paneId ?? ""}
          refreshKey={refreshKey}
          cap={capability}
          onChanged={onChanged}
          io={io}
        />
      ) : null}
      {section === "commit" ? (
        <CommitSection
          machine={machine}
          paneId={paneId ?? ""}
          cap={capability}
          onChanged={onChanged}
          io={io}
        />
      ) : null}
      {section === "history" ? (
        <HistorySection
          machine={machine}
          paneId={paneId ?? ""}
          refreshKey={refreshKey}
          cap={capability}
          io={io}
        />
      ) : null}
      {section === "compare" ? (
        <CompareSection
          machine={machine}
          paneId={paneId ?? ""}
          refreshKey={refreshKey}
          cap={capability}
          io={io}
        />
      ) : null}
      {section === "sync" ? (
        <SyncSection
          machine={machine}
          paneId={paneId ?? ""}
          state={status}
          cap={capability}
          onChanged={onChanged}
          io={io}
        />
      ) : null}
      {section === "pr" ? (
        <ForgeSection
          machine={machine}
          paneId={paneId ?? ""}
          cap={capability}
          refreshKey={refreshKey}
          onChanged={onChanged}
          io={io}
        />
      ) : null}
    </div>
  );

  return (
    <GitSurfaceView
      paneId={paneId}
      status={status}
      refreshing={refreshing}
      section={section}
      onSectionChange={setSection}
      onRefresh={() => setRefreshKey((k) => k + 1)}
      sectionContent={sectionContent}
    />
  );
}
