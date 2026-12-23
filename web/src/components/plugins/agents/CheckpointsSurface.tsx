/*
 * Checkpoints surface (issue #260, ADR-0016): consumes
 * `herdr-plugins.checkpoints/v1` through `plugin_call` only — the
 * plugin owns capture, hidden refs (`refs/herdr-plugins/checkpoints/…`)
 * and the state index; this surface lists, shows, diffs, creates and
 * deletes explicitly.
 *
 * Honest-state rules:
 * - `show` reports `ref.exists:false` when the hidden ref was deleted
 *   or moved out-of-band; the entry still renders with that flag, never
 *   dropped or upgraded.
 * - `delete` is idempotent: `ref_existed:false` and plugin `warnings`
 *   are shown verbatim.
 * - `diff` truncation (`--max-bytes` cap) is surfaced as a notice, not
 *   hidden.
 * - `plan` previews restore before it runs: `untracked_to_delete`
 *   files are PERMANENTLY deleted and are labelled as such.
 * - `restore` is gated twice: the `plan` preview and an explicit
 *   confirm. `shared_worktree`/`session_unreachable` show the pane ids
 *   and offer `--force` only as a separate, clearly-labelled action —
 *   never implicit. Mutation-phase failures surface the plugin's
 *   `pre_restore_*` fields with a recovery affordance.
 * - Since the @55df8d0a re-pin (hoxay-plugins #74) entries carry
 *   `kind` (manual/auto/pre_restore) shown as a badge, and every
 *   command payload may carry `auto_captures` drain outcomes —
 *   captured ids, skipped pane reasons and `session_unreachable` are
 *   rendered wherever they arrive, never swallowed. Auto-capture
 *   granularity is herdr `agent_status` work-units, NOT per-turn.
 *   `create --auto` exists only as an explicit opt-in label; no
 *   agent-driven trigger is fabricated here.
 * - Since the @ae4f214 re-pin (hoxay-plugins #75/#94, ADR-0024)
 *   `save` captures multi-repo groups under a shared `group_id`
 *   (explicit repo list, focused pane, or live session discovery with
 *   `skipped_panes` shown), `list --group` filters and entries badge
 *   their group, `restore-group` restores every member per-repo with
 *   per-repo results, and `gc`/`prune` run only after a mandatory
 *   dry-run preview (`would_delete`/`orphans`/`unreachable`/policy
 *   shown). Partial group outcomes keep every per-repo
 *   `ok:false` entry visible — never collapsed into a generic error.
 *
 * Issue #409: re-composed on the #407 conformance baseline — T3
 * `ThreadDetailsSection` section treatment via `SurfaceDetailsSection`,
 * `SurfaceEmpty`/`SurfaceLoadingRows`/`SurfaceNote` for every
 * empty/loading/error state, `text-sm`/`text-xs`/`text-2xs` hierarchy
 * (primary/secondary/metadata), no bespoke card chrome around forms.
 */
import { useCallback, useEffect, useMemo, useState } from "react";
import { RefreshIcon } from "../../ui/actions/refresh-icon.tsx";

import { StatusBadge } from "../../ui/feedback/status-badge.tsx";
import { Button } from "../../ui/actions/button.tsx";
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyTitle,
} from "../../ui/feedback/empty.tsx";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogTitle,
} from "../../ui/overlays/dialog.tsx";
import { Input, Label, Textarea } from "../../ui/fields/input.tsx";
import { Switch } from "../../ui/actions/switch.tsx";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "../../ui/fields/select.tsx";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../ui/overlays/tooltip.tsx";
import {
  MutationFeedback,
  SurfaceDetailsSection,
  SurfaceEmpty,
  SurfaceGroupHeader,
  SurfaceLoadingRows,
  SurfaceNote,
} from "../surfaceLayout.tsx";
import type { PaneInfo } from "../../../../../shared/protocol.ts";
import {
  checkpointsCapability,
  classifyCheckpointsError,
  createCheckpoint,
  deleteCheckpoint,
  fetchCheckpointDiff,
  fetchCheckpointPlan,
  fetchCheckpointShow,
  fetchCheckpointsGc,
  fetchCheckpointsList,
  fetchCheckpointsPrune,
  restoreCheckpoint,
  restoreCheckpointGroup,
  saveCheckpoints,
  type AutoCapturesReport,
  type CheckpointCreateResult,
  type CheckpointDeleteResult,
  type CheckpointDiffResult,
  type CheckpointEntry,
  type CheckpointGcResult,
  type CheckpointPlanResult,
  type CheckpointPruneResult,
  type CheckpointRestoreGroupResult,
  type CheckpointRestoreResult,
  type CheckpointSaveResult,
  type CheckpointShowResult,
  type CheckpointsCapability,
  type CheckpointsError,
  type CheckpointsListResult,
} from "../../../shell/plugins/activity/checkpoints.ts";

/**
 * Injectable plugin I/O for the surface (issue #939): every fetch and
 * mutation the sections issue flows through this bag so the story
 * fixture can mount the real view tree with prop-driven results while
 * the product container binds the real `checkpoints.ts` functions.
 * Keeping the calls behind `io` preserves every loading/error/empty/
 * mutation branch — nothing is stubbed at the render layer.
 */
export interface CheckpointsSurfaceIo {
  checkpointsCapability: typeof checkpointsCapability;
  fetchCheckpointsList: typeof fetchCheckpointsList;
  fetchCheckpointShow: typeof fetchCheckpointShow;
  fetchCheckpointDiff: typeof fetchCheckpointDiff;
  fetchCheckpointPlan: typeof fetchCheckpointPlan;
  fetchCheckpointsGc: typeof fetchCheckpointsGc;
  fetchCheckpointsPrune: typeof fetchCheckpointsPrune;
  createCheckpoint: typeof createCheckpoint;
  saveCheckpoints: typeof saveCheckpoints;
  restoreCheckpoint: typeof restoreCheckpoint;
  restoreCheckpointGroup: typeof restoreCheckpointGroup;
  deleteCheckpoint: typeof deleteCheckpoint;
}

const REAL_CHECKPOINTS_IO: CheckpointsSurfaceIo = {
  checkpointsCapability,
  fetchCheckpointsList,
  fetchCheckpointShow,
  fetchCheckpointDiff,
  fetchCheckpointPlan,
  fetchCheckpointsGc,
  fetchCheckpointsPrune,
  createCheckpoint,
  saveCheckpoints,
  restoreCheckpoint,
  restoreCheckpointGroup,
  deleteCheckpoint,
};

const UNAVAILABLE_LABELS: Record<string, string> = {
  not_installed: "checkpoints plugin not installed",
  disabled: "checkpoints plugin disabled",
  incompatible: "checkpoints contract incompatible",
  unreachable: "checkpoints host unreachable",
  error: "checkpoints unavailable",
};

const PLUGIN_ERROR_LABELS: Record<string, string> = {
  not_a_repo: "not a git repository",
  bare_repo: "bare repository (no work tree)",
  empty_repo: "repository has no commits yet",
  sparse_checkout: "sparse checkout not supported by checkpoints v1",
  unknown_checkpoint: "unknown checkpoint",
  cross_repo: "checkpoints belong to different repositories",
  pane_not_found: "pane not found in session snapshot",
  no_pane_cwd: "pane has no cwd",
  git_missing: "git not found on the host",
  timeout: "git command timed out",
  git_error: "git error",
  usage: "invalid arguments",
  repo_mismatch: "target is not a worktree of this repository",
  checkpoint_ref_missing: "checkpoint hidden ref no longer exists",
  shared_worktree: "worktree is shared by other live panes",
  session_unreachable: "herdr session unreachable — isolation cannot be proven",
  restore_failed: "restore failed",
  clean_failed: "untracked-file cleanup failed",
  clean_incomplete: "untracked-file cleanup did not converge",
  restore_verify_failed: "post-restore verification failed",
  unknown_group: "unknown checkpoint group",
  partial_save: "partial group save — see per-repo results",
  partial_restore: "partial group restore — see per-repo results",
  unreachable_repos: "no repository could be evaluated",
  plugin_error: "checkpoints plugin error",
};

function pluginErrorLabel(code: string): string {
  return PLUGIN_ERROR_LABELS[code] ?? `checkpoints error (${code})`;
}

/** One-line classified reason for a failed plugin call. */
function checkpointsErrorText(error: unknown): string {
  const classified: CheckpointsError = classifyCheckpointsError(error);
  if (classified.kind === "unavailable") {
    return (
      UNAVAILABLE_LABELS[classified.reason] ??
      UNAVAILABLE_LABELS["error"] ??
      "checkpoints unavailable"
    );
  }
  return `${pluginErrorLabel(classified.code)}${classified.detail ? ` — ${classified.detail}` : ""}`;
}

/** True when the host advertises `command`; null cap = still probing. */
function supports(cap: CheckpointsCapability | null | undefined, command: string): boolean | null {
  if (cap === undefined) return null;
  if (cap === null) return false;
  return cap.commands.has(command);
}

/** String list carried in a classified plugin error's `fields`. */
function errorFieldStrings(
  classified: CheckpointsError | null,
  key: string,
): string[] {
  if (classified === null || classified.kind !== "plugin") return [];
  const value = classified.fields?.[key];
  return Array.isArray(value)
    ? value.filter((v): v is string => typeof v === "string")
    : [];
}

/** Single string carried in a classified plugin error's `fields`. */
function errorFieldString(
  classified: CheckpointsError | null,
  key: string,
): string | null {
  if (classified === null || classified.kind !== "plugin") return null;
  const value = classified.fields?.[key];
  return typeof value === "string" && value !== "" ? value : null;
}

/** Same probe against `mutation_commands`. */
function supportsMutation(
  cap: CheckpointsCapability | null | undefined,
  command: string,
): boolean | null {
  if (cap === undefined) return null;
  if (cap === null) return false;
  return cap.mutationCommands.has(command);
}

const UNSUPPORTED_TEXT = "not supported by this plugin version";

/* --------------------- provenance + auto-capture UI -------------------- */

const KIND_LABELS: Record<string, string> = {
  manual: "manual",
  auto: "auto",
  pre_restore: "pre-restore",
};

function kindLabel(kind: string): string {
  return KIND_LABELS[kind] ?? kind;
}

/**
 * Capture-provenance badge. `auto`/`pre_restore` get distinct variants;
 * `manual` (including pre-#74 entries with no `kind`) stays outline and
 * unknown future kinds render their raw value — never relabelled.
 */
function KindBadge({ kind }: { kind: string }) {
  return <span className="text-2xs text-muted-foreground">{kindLabel(kind)}</span>;
}

/**
 * Honest drain-outcome notice for the `auto_captures` block every
 * command payload may carry: captured count, per-pane skip reasons and
 * the `session_unreachable` note (marks stay pending). Rendered wherever
 * a result carries the block — never swallowed.
 */
function AutoCapturesNote({
  report,
}: {
  report: AutoCapturesReport | null | undefined;
}) {
  if (report == null) return null;
  const segments: string[] = [];
  if (report.captured.length > 0) {
    segments.push(
      `${report.captured.length} work-unit checkpoint${report.captured.length === 1 ? "" : "s"} auto-captured`,
    );
  }
  if (report.skipped.length > 0) {
    segments.push(
      `skipped ${report.skipped.map((s) => `${s.pane_id} (${s.reason})`).join(", ")}`,
    );
  }
  if (report.session_unreachable) {
    segments.push("herdr session unreachable — pending captures stay queued");
  }
  if (segments.length === 0) return null;
  return (
    <SurfaceNote>auto-capture: {segments.join("; ")}</SurfaceNote>
  );
}

/** One-line suffix appended to mutation notices carrying auto_captures. */
function describeAutoCaptures(report: AutoCapturesReport | null): string {
  if (report === null) return "";
  const parts: string[] = [];
  if (report.captured.length > 0) {
    parts.push(
      `${report.captured.length} work-unit checkpoint${report.captured.length === 1 ? "" : "s"} auto-captured`,
    );
  }
  if (report.skipped.length > 0) {
    parts.push(
      `${report.skipped.length} skipped (${report.skipped.map((s) => `${s.pane_id}: ${s.reason}`).join(", ")})`,
    );
  }
  if (report.session_unreachable) {
    parts.push("session unreachable — captures stay pending");
  }
  return parts.length > 0 ? ` — auto-capture: ${parts.join("; ")}` : "";
}

function formatTime(iso: string | null): string {
  if (iso === null || iso === "") return "—";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleString();
}

function repoLabel(root: string): string {
  const trimmed = root.replace(/\/+$/, "");
  const parts = trimmed.split("/").filter((p) => p !== "");
  return parts[parts.length - 1] ?? root;
}

function checkpointTitle(entry: CheckpointEntry): string {
  return entry.label !== null && entry.label !== "" ? entry.label : entry.id;
}

/* ------------------------------ create form ---------------------------- */

function CreateForm({
  machine,
  io,
  pane,
  canCreate,
  onCreated,
}: {
  machine: string;
  io: CheckpointsSurfaceIo;
  pane: PaneInfo | null;
  canCreate: boolean;
  onCreated: () => void;
}) {
  const [mode, setMode] = useState<"pane" | "repo">("pane");
  const [repoPath, setRepoPath] = useState("");
  const [label, setLabel] = useState("");
  const [auto, setAuto] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  // Without a focused pane the only honest target is an explicit repo path.
  const effectiveMode = pane !== null && mode === "pane" ? "pane" : "repo";
  const targetValid =
    effectiveMode === "pane" ? pane !== null : repoPath.trim() !== "";

  const submit = async () => {
    if (!targetValid) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const result = await io.createCheckpoint(
        machine,
        effectiveMode === "pane"
          ? { paneId: pane?.pane_id }
          : { repo: repoPath.trim() },
        {
          label: label.trim() === "" ? undefined : label,
          auto,
        },
      );
      const warnings =
        result.warnings.length > 0 ? ` — ${result.warnings.join("; ")}` : "";
      setNotice(
        `checkpoint ${result.checkpoint.id} captured${result.checkpoint.kind === "auto" ? " (kind:auto)" : ""}${warnings}${describeAutoCaptures(result.auto_captures)}`,
      );
      setLabel("");
      onCreated();
    } catch (err: unknown) {
      setError(checkpointsErrorText(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex flex-col gap-2">
      {/* Container queries, not viewport `sm:`: the surface lives in a
          docked panel/sheet whose width is unrelated to the window, so
          viewport breakpoints collapsed these fields into unreadable
          slivers at narrow panel widths (issue #480). */}
      <div className="grid gap-2 @md:grid-cols-2">
        <div className="flex flex-col gap-1">
          <Label>Target</Label>
          <Select
            value={effectiveMode}
            onValueChange={(value) => setMode(value === "repo" ? "repo" : "pane")}
          >
            <SelectTrigger aria-label="Checkpoint target">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {pane !== null ? (
                <SelectItem value="pane">Focused pane ({pane.pane_id})</SelectItem>
              ) : null}
              <SelectItem value="repo">Repository path</SelectItem>
            </SelectContent>
          </Select>
        </div>
        {effectiveMode === "repo" ? (
          <div className="flex flex-col gap-1">
            <Label>Repo path</Label>
            <Input
              size="sm"
              font="mono"
              value={repoPath}
              onChange={(e) => setRepoPath(e.target.value)}
              placeholder="path/inside/repo"
            />
          </div>
        ) : (
          <div className="flex items-end text-xs text-muted-foreground">
            captures the work tree of the pane&apos;s repo
          </div>
        )}
        <div className="flex flex-col gap-1 @md:col-span-2">
          <Label>Label (optional)</Label>
          <Input
            size="sm"
            value={label}
            onChange={(e) => setLabel(e.target.value)}
            placeholder="e.g. before refactor"
          />
        </div>
        <div className="flex items-center gap-2 text-xs text-muted-foreground @md:col-span-2">
          <Switch
            size="sm"
            checked={auto}
            onCheckedChange={(checked) => setAuto(checked === true)}
            aria-label="Record as auto checkpoint"
          />
          <span>
            Record as auto — marks the entry{" "}
            <span className="font-mono">kind:&quot;auto&quot;</span> for
            agent-detected work-unit boundaries. It only labels this
            capture; the plugin&apos;s agent-status hook captures
            work-units automatically regardless.
          </span>
        </div>
      </div>
      <div className="flex items-center gap-2">
        <Button
          size="xs"
          variant="secondary"
          disabled={!canCreate || busy || !targetValid}
          onClick={() => void submit()}
        >
          {busy ? "Capturing…" : "Capture checkpoint"}
        </Button>
        {canCreate === false ? (
          <span className="text-2xs text-muted-foreground">{UNSUPPORTED_TEXT} (create)</span>
        ) : null}
      </div>
      <MutationFeedback error={error} notice={notice} />
    </div>
  );
}

/* ---------------------------- save group ------------------------------- */

/**
 * `save` — multi-repo checkpoint group. Repo set modes mirror the
 * contract: live discovery across session pane cwds (default), the
 * focused pane's repo, or an explicit repo list (one path per line).
 * Partial captures render every per-repo result — `ok:false` entries
 * with their plugin error kind — plus `skipped_panes` for cwds that
 * are not repos; never collapsed into a generic failure.
 */
function SaveGroupForm({
  machine,
  io,
  pane,
  canSave,
  onSaved,
}: {
  machine: string;
  io: CheckpointsSurfaceIo;
  pane: PaneInfo | null;
  canSave: boolean;
  onSaved: () => void;
}) {
  const [mode, setMode] = useState<"discover" | "pane" | "repos">("discover");
  const [reposText, setReposText] = useState("");
  const [label, setLabel] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<CheckpointSaveResult | null>(null);

  const effectiveMode = mode === "pane" && pane === null ? "discover" : mode;
  const repos = reposText
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line !== "");
  const targetValid = effectiveMode !== "repos" || repos.length > 0;

  const submit = async () => {
    if (!targetValid) return;
    setBusy(true);
    setError(null);
    setResult(null);
    try {
      const target =
        effectiveMode === "repos"
          ? { repos }
          : effectiveMode === "pane" && pane !== null
            ? { paneId: pane.pane_id }
            : {};
      setResult(
        await io.saveCheckpoints(machine, target, {
          label: label.trim() === "" ? undefined : label.trim(),
        }),
      );
      onSaved();
    } catch (err: unknown) {
      setError(checkpointsErrorText(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex flex-col gap-2">
      <div className="grid gap-2 @md:grid-cols-2">
        <div className="flex flex-col gap-1">
          <Label>Repo set</Label>
          <Select
            value={effectiveMode}
            onValueChange={(value) =>
              setMode(value === "repos" ? "repos" : value === "pane" ? "pane" : "discover")
            }
          >
            <SelectTrigger aria-label="Save group repo set">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="discover">
                All session repos (live discovery)
              </SelectItem>
              {pane !== null ? (
                <SelectItem value="pane">Focused pane ({pane.pane_id})</SelectItem>
              ) : null}
              <SelectItem value="repos">Repository list</SelectItem>
            </SelectContent>
          </Select>
        </div>
        {effectiveMode === "repos" ? (
          <div className="flex flex-col gap-1">
            <Label>Repo paths (one per line)</Label>
            <Textarea
              value={reposText}
              onChange={(e) => setReposText(e.target.value)}
              placeholder={"path/to/repo-a\npath/to/repo-b"}
              className="min-h-14"
              aria-label="Save group repository paths"
            />
          </div>
        ) : effectiveMode === "pane" ? (
          <div className="flex items-end text-xs text-muted-foreground">
            captures the work tree of the pane&apos;s repo only
          </div>
        ) : (
          <div className="flex items-end text-xs text-muted-foreground">
            captures every repo resolved from live pane cwds; non-repo
            cwds are reported as skipped
          </div>
        )}
        <div className="flex flex-col gap-1 @md:col-span-2">
          <Label>Label (optional — applied to every captured entry)</Label>
          <Input
            size="sm"
            value={label}
            onChange={(e) => setLabel(e.target.value)}
            placeholder="e.g. release prep"
          />
        </div>
      </div>
      <div className="flex items-center gap-2">
        <Button
          size="xs"
          variant="secondary"
          disabled={!canSave || busy || !targetValid}
          onClick={() => void submit()}
        >
          {busy ? "Saving…" : "Save group"}
        </Button>
        {canSave === false ? (
          <span className="text-2xs text-muted-foreground">{UNSUPPORTED_TEXT} (save)</span>
        ) : null}
      </div>
      <MutationFeedback error={error} notice={null} />
      {result !== null ? <SaveGroupReport result={result} /> : null}
    </div>
  );
}

/** Per-repo result list for a `save` payload — partial stays visible. */
function SaveGroupReport({ result }: { result: CheckpointSaveResult }) {
  return (
    <div className="flex flex-col gap-1.5 rounded-md border border-border/60 bg-muted/30 p-2 text-xs">
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-medium">
          {result.ok
            ? `saved ${result.succeeded}/${result.total} repos`
            : `partial save — ${result.succeeded}/${result.total} repos captured`}
        </span>
        {result.group !== null ? (
          <span className="font-mono text-2xs text-muted-foreground">{result.group}</span>
        ) : null}
      </div>
      {result.results.map((item) => (
        <div key={item.repo_root} className="flex items-center gap-2">
          <span className="min-w-0 flex-1 truncate font-mono">
            {repoLabel(item.repo_root)}
          </span>
          {item.ok ? (
            <>
              <span className="font-mono text-2xs text-muted-foreground">{item.checkpoint.id}</span>
              {item.checkpoint.kind !== "manual" ? (
                <KindBadge kind={item.checkpoint.kind} />
              ) : null}
            </>
          ) : (
            <span className="text-destructive">
              {pluginErrorLabel(item.error.kind)} — {item.error.message}
            </span>
          )}
        </div>
      ))}
      {result.skipped_panes.length > 0 ? (
        <div className="text-muted-foreground">
          skipped panes (not repos):{" "}
          {result.skipped_panes
            .map((p) => `${p.pane_id} (${p.reason})`)
            .join(", ")}
        </div>
      ) : null}
      {result.error !== null ? (
        <div className="text-warning-foreground">
          {pluginErrorLabel(result.error.kind)} — {result.error.message}
        </div>
      ) : null}
      <AutoCapturesNote report={result.auto_captures} />
    </div>
  );
}

/* ------------------------------- list ---------------------------------- */

function CheckpointList({
  result,
  selectedId,
  onSelect,
}: {
  result: CheckpointsListResult | null;
  selectedId: string | null;
  onSelect: (id: string | null) => void;
}) {

  return (
    <div className="flex max-h-72 flex-col gap-0.5 overflow-auto pr-1">
      {result?.checkpoints.map((entry) => {
        const selected = entry.id === selectedId;
        return (
          // oxlint-disable-next-line herdr-t3/no-raw-control -- composite selection row, same pattern as GitSurface file rows
          <button
            key={entry.id}
            type="button"
            onClick={() => onSelect(selected ? null : entry.id)}
            className={`flex items-center gap-2 rounded-sm px-1.5 py-1.5 text-left outline-none hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring ${
              selected ? "bg-accent" : ""
            }`}
          >
            <span className="min-w-0 flex-1">
              <span className="block truncate text-xs font-medium">
                {checkpointTitle(entry)}
              </span>
              <span className="block truncate font-mono text-2xs text-muted-foreground">
                {repoLabel(entry.repo_root)} · {formatTime(entry.created_at)}
                {entry.branch !== null ? ` · ${entry.branch}` : ""}
              </span>
            </span>
            {entry.group_id !== null ? (
              <span className="font-mono text-2xs text-muted-foreground">{entry.group_id}</span>
            ) : null}
            {/* manual is the default provenance — badge only
                non-default kinds to keep rows quiet; detail shows all. */}
            {entry.kind !== "manual" ? <KindBadge kind={entry.kind} /> : null}
            {entry.submodules.length > 0 ? (
              <span className="text-2xs text-muted-foreground">submodules</span>
            ) : null}
          </button>
        );
      })}
      {result !== null && result.truncated ? (
        <SurfaceNote className="px-1.5 pt-1">
          showing {result.count} of {result.total} — raise the limit or narrow the repo filter
        </SurfaceNote>
      ) : null}
    </div>
  );
}

/* ------------------------------- restore -------------------------------- */

const ISOLATION_LABELS: Record<string, string> = {
  isolated: "isolated (no other panes in the worktree)",
  single_pane: "single pane",
  no_panes: "no panes",
  forced: "forced (--force bypassed the isolation check)",
};

/** Read-only `plan` preview — shown before any restore can run. */
function PlanPreview({ plan }: { plan: CheckpointPlanResult }) {
  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex flex-wrap items-center gap-2 text-xs">
        <span className="text-muted-foreground">files to change:</span>
        <span className="font-mono">{plan.files_to_change}</span>
        <span className="text-muted-foreground">untracked to delete:</span>
        <span className="font-mono">{plan.untracked_to_delete}</span>
        {plan.already_matches ? (
          <StatusBadge size="sm" status="neutral">
            already matches
          </StatusBadge>
        ) : null}
        {plan.ref !== null && !plan.ref.exists ? (
          <StatusBadge size="sm" status="warning">
            ref missing — planning recorded commit
          </StatusBadge>
        ) : null}
      </div>
      {plan.untracked_to_delete > 0 ? (
        <div className="text-xs text-warning-foreground">
          {plan.untracked_to_delete} untracked file
          {plan.untracked_to_delete === 1 ? "" : "s"} will be{" "}
          <span className="font-medium">permanently deleted</span> by restore
          (git clean -fd) — this cannot be undone.
        </div>
      ) : null}
      {plan.warnings.map((warning) => (
        <SurfaceNote key={warning}>{warning}</SurfaceNote>
      ))}
    </div>
  );
}

/**
 * Restore confirm dialog. The `plan` preview is fetched on open (and on
 * explicit refresh after a `--repo` override) and gates the Restore
 * button. `shared_worktree`/`session_unreachable` failures render the
 * pane ids and offer `--force` only as a separate labelled action;
 * mutation-phase failures surface `pre_restore_*` with a recovery
 * affordance.
 */
function RestoreDialog({
  machine,
  io,
  entry,
  onClose,
  onRestored,
  onSelectCheckpoint,
}: {
  machine: string;
  io: CheckpointsSurfaceIo;
  entry: CheckpointEntry;
  onClose: () => void;
  onRestored: () => void;
  onSelectCheckpoint: (id: string) => void;
}) {
  const [repoOverride, setRepoOverride] = useState("");
  const [plan, setPlan] = useState<CheckpointPlanResult | null>(null);
  const [planLoading, setPlanLoading] = useState(false);
  const [planError, setPlanError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<CheckpointRestoreResult | null>(null);
  const [failure, setFailure] = useState<CheckpointsError | null>(null);

  const repoArg = repoOverride.trim() === "" ? undefined : repoOverride.trim();

  const loadPlan = useCallback(() => {
    setPlanLoading(true);
    setPlanError(null);
    io.fetchCheckpointPlan(machine, entry.id, { repo: repoArg })
      .then(setPlan)
      .catch((err: unknown) => {
        setPlan(null);
        setPlanError(checkpointsErrorText(err));
      })
      .finally(() => setPlanLoading(false));
    // repoArg is read at call time; refresh is explicit via the button.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [machine, entry.id, io]);

  useEffect(() => {
    loadPlan();
  }, [loadPlan]);

  const runRestore = async (force: boolean) => {
    setBusy(true);
    setFailure(null);
    try {
      setResult(await io.restoreCheckpoint(machine, entry.id, { repo: repoArg, force }));
    } catch (err: unknown) {
      setFailure(classifyCheckpointsError(err));
    } finally {
      setBusy(false);
    }
  };

  const failureCode = failure?.kind === "plugin" ? failure.code : null;
  const sharingPanes = errorFieldStrings(failure, "panes");
  const preRestoreId = errorFieldString(failure, "pre_restore_checkpoint_id");
  const canForce =
    failureCode === "shared_worktree" || failureCode === "session_unreachable";

  const close = () => {
    onClose();
    if (result !== null) onRestored();
  };

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
    >
      <DialogContent className="max-w-lg">
        <DialogHeader>
          <DialogTitle>Restore checkpoint?</DialogTitle>
          <DialogDescription>
            Restores the worktree and index of{" "}
            <span className="font-mono">{entry.repo_root}</span> to checkpoint{" "}
            <span className="font-mono">{checkpointTitle(entry)}</span>. A
            pre-restore checkpoint is always captured first as the recovery
            path; untracked files absent from the checkpoint are permanently
            deleted.
          </DialogDescription>
        </DialogHeader>

        <DialogPanel>
          <div className="flex flex-col gap-3">
            <div className="flex flex-col gap-1">
              <Label>
                Target worktree (optional — defaults to the checkpoint&apos;s
                repo root; another worktree of the same repository only)
              </Label>
              <Input
                size="sm"
                font="mono"
                value={repoOverride}
                onChange={(e) => setRepoOverride(e.target.value)}
                placeholder={entry.repo_root}
              />
            </div>
            <div className="flex items-center gap-2">
              <Button
                size="xs"
                variant="ghost"
                onClick={loadPlan}
                disabled={planLoading || busy}
              >
                {planLoading ? "Previewing…" : "Refresh preview"}
              </Button>
            </div>
            {planLoading && plan === null ? (
              <SurfaceLoadingRows label="Computing restore preview" rows={3} />
            ) : planError !== null ? (
              <SurfaceNote tone="error">preview unavailable: {planError}</SurfaceNote>
            ) : plan !== null ? (
              <>
                <PlanPreview plan={plan} />
                <AutoCapturesNote report={plan.auto_captures} />
              </>
            ) : null}

            {failure !== null ? (
              <div className="flex flex-col gap-1.5 rounded-md border border-destructive/40 p-2">
                <SurfaceNote tone="error">
                  {failure.kind === "plugin"
                    ? `${pluginErrorLabel(failure.code)}${failure.detail ? ` — ${failure.detail}` : ""}`
                    : checkpointsErrorText(failure)}
                </SurfaceNote>
                {sharingPanes.length > 0 ? (
                  <SurfaceNote>
                    sharing panes:{" "}
                    <span className="font-mono">{sharingPanes.join(", ")}</span>
                  </SurfaceNote>
                ) : null}
                {preRestoreId !== null ? (
                  <div className="flex flex-col gap-1.5">
                    <SurfaceNote>
                      A pre-restore checkpoint{" "}
                      <span className="font-mono">{preRestoreId}</span> was
                      captured before the failure — restore it to recover the
                      previous state.
                    </SurfaceNote>
                    <div>
                      <Button
                        size="xs"
                        variant="secondary"
                        onClick={() => {
                          onSelectCheckpoint(preRestoreId);
                          close();
                        }}
                      >
                        Open pre-restore checkpoint
                      </Button>
                    </div>
                  </div>
                ) : null}
                {canForce ? (
                  <div className="flex flex-col gap-1.5">
                    <SurfaceNote tone="warning">
                      Forcing bypasses the shared-worktree isolation check —
                      other panes may be editing this worktree right now.
                    </SurfaceNote>
                    <div>
                      <Button
                        size="xs"
                        variant="destructive"
                        disabled={busy}
                        onClick={() => void runRestore(true)}
                      >
                        {busy ? "Restoring…" : "Force restore anyway"}
                      </Button>
                    </div>
                  </div>
                ) : null}
              </div>
            ) : null}

            {result !== null ? (
              <div className="flex flex-col gap-1.5 rounded-md border border-border/60 bg-muted/30 p-2 text-xs">
                <div>
                  restored commit{" "}
                  <span className="font-mono">{result.restored_commit ?? "—"}</span>
                </div>
                <div>
                  isolation:{" "}
                  {result.isolation !== null
                    ? (ISOLATION_LABELS[result.isolation] ?? result.isolation)
                    : "—"}
                  {result.sharing_panes.length > 0
                    ? ` (sharing: ${result.sharing_panes.join(", ")})`
                    : ""}
                </div>
                <div>
                  clean passes: {result.clean_passes ?? "—"}
                </div>
                {result.pre_restore !== null ? (
                  <div>
                    pre-restore checkpoint{" "}
                    <span className="font-mono">{result.pre_restore.id}</span>{" "}
                    <span className="font-mono text-muted-foreground">
                      {result.pre_restore.commit}
                    </span>
                    {result.pre_restore.label !== null
                      ? ` (${result.pre_restore.label})`
                      : ""}
                  </div>
                ) : null}
                {result.warnings.map((warning) => (
                  <SurfaceNote key={warning}>{warning}</SurfaceNote>
                ))}
                <AutoCapturesNote report={result.auto_captures} />
              </div>
            ) : null}
          </div>
        </DialogPanel>

        <DialogFooter>
          <Button size="sm" variant="ghost" onClick={close}>
            {result !== null ? "Done" : "Cancel"}
          </Button>
          {result === null ? (
            <Button
              size="sm"
              variant="destructive"
              disabled={busy || plan === null || planError !== null}
              onClick={() => void runRestore(false)}
            >
              {busy ? "Restoring…" : "Restore"}
            </Button>
          ) : null}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/* --------------------------- restore group ----------------------------- */

/** Failure kinds that make `--force` an honest retry option. */
const GROUP_FORCE_KINDS = new Set(["shared_worktree", "session_unreachable"]);

function groupRestoreErrorFields(
  fields: Record<string, unknown>,
  key: string,
): string[] {
  const value = fields[key];
  return Array.isArray(value)
    ? value.filter((v): v is string => typeof v === "string")
    : [];
}

/**
 * `restore-group` confirm + per-repo result dialog. Every member goes
 * through the full restore pipeline (isolation check + mandatory
 * pre-restore checkpoint); partial restores keep each failed repo's
 * error kind/message/panes visible — never collapsed. `--force` is
 * offered only when a member failed with `shared_worktree` /
 * `session_unreachable`, and re-runs the WHOLE group upstream.
 */
function RestoreGroupDialog({
  machine,
  io,
  groupId,
  members,
  onClose,
  onRestored,
}: {
  machine: string;
  io: CheckpointsSurfaceIo;
  groupId: string;
  /** Known members from the current list — the plugin restores ALL
   * state entries under the group id, so this may be a subset. */
  members: CheckpointEntry[];
  onClose: () => void;
  onRestored: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<CheckpointRestoreGroupResult | null>(null);
  const [failure, setFailure] = useState<CheckpointsError | null>(null);

  const run = async (force: boolean) => {
    setBusy(true);
    setFailure(null);
    try {
      setResult(await io.restoreCheckpointGroup(machine, groupId, { force }));
    } catch (err: unknown) {
      setFailure(classifyCheckpointsError(err));
    } finally {
      setBusy(false);
    }
  };

  const memberRepos = useMemo(
    () => [...new Set(members.map((m) => m.repo_root))],
    [members],
  );
  const canForce =
    result !== null &&
    result.results.some(
      (r) => !r.ok && GROUP_FORCE_KINDS.has(r.error.kind),
    );

  const close = () => {
    onClose();
    if (result !== null) onRestored();
  };

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
    >
      <DialogContent className="max-w-lg">
        <DialogHeader>
          <DialogTitle>Restore checkpoint group?</DialogTitle>
          <DialogDescription>
            Restores every checkpoint recorded under group{" "}
            <span className="font-mono">{groupId}</span> — one repo at a
            time, each through the full restore pipeline. A pre-restore
            checkpoint is captured per repo before any mutation;
            untracked files absent from each checkpoint are permanently
            deleted. The plugin restores all state entries under this
            group id{members.length > 0 ? ` (${members.length} visible in the current list)` : ""}.
          </DialogDescription>
        </DialogHeader>

        <DialogPanel>
          <div className="flex flex-col gap-3">
            {memberRepos.length > 0 ? (
              <div className="flex flex-col gap-1">
                <SurfaceGroupHeader title="Member repos" />
                {memberRepos.map((root) => (
                  <div key={root} className="truncate font-mono text-2xs">
                    {root}
                  </div>
                ))}
              </div>
            ) : null}

            {failure !== null ? (
              <SurfaceNote tone="error">
                {failure.kind === "plugin"
                  ? `${pluginErrorLabel(failure.code)}${failure.detail ? ` — ${failure.detail}` : ""}`
                  : checkpointsErrorText(failure)}
              </SurfaceNote>
            ) : null}

            {result !== null ? (
              <div className="flex flex-col gap-1.5">
                <div
                  className={`text-xs font-medium ${result.ok ? "text-muted-foreground" : "text-warning-foreground"}`}
                >
                  {result.ok
                    ? `restored ${result.succeeded}/${result.total} repos`
                    : `partial restore — ${result.succeeded}/${result.total} repos restored`}
                </div>
                {result.results.map((item) => (
                  <div
                    key={item.id}
                    className="flex flex-col gap-0.5 rounded-md border border-border/60 bg-muted/30 p-2 text-xs"
                  >
                    <div className="flex items-center gap-2">
                      <span className="min-w-0 flex-1 truncate font-mono">
                        {repoLabel(item.repo_root)}
                      </span>
                      <span className="font-mono text-2xs text-muted-foreground">
                        {item.id}
                      </span>
                      {item.ok ? (
                        <StatusBadge size="sm" status="ok">
                          restored
                        </StatusBadge>
                      ) : (
                        <StatusBadge size="sm" status="error">
                          failed
                        </StatusBadge>
                      )}
                    </div>
                    {item.ok ? (
                      <div className="text-muted-foreground">
                        commit{" "}
                        <span className="font-mono">
                          {item.restored_commit ?? "—"}
                        </span>
                        {item.isolation !== null
                          ? ` · isolation: ${ISOLATION_LABELS[item.isolation] ?? item.isolation}`
                          : ""}
                        {item.pre_restore !== null ? (
                          <>
                            {" "}
                            · pre-restore{" "}
                            <span className="font-mono">{item.pre_restore.id}</span>
                          </>
                        ) : null}
                      </div>
                    ) : (
                      <div className="flex flex-col gap-0.5">
                        <SurfaceNote tone="error">
                          {pluginErrorLabel(item.error.kind)} — {item.error.message}
                        </SurfaceNote>
                        {groupRestoreErrorFields(item.error.fields, "panes")
                          .length > 0 ? (
                          <SurfaceNote>
                            sharing panes:{" "}
                            <span className="font-mono">
                              {groupRestoreErrorFields(item.error.fields, "panes").join(
                                ", ",
                              )}
                            </span>
                          </SurfaceNote>
                        ) : null}
                        {typeof item.error.fields["pre_restore_checkpoint_id"] ===
                        "string" ? (
                          <SurfaceNote>
                            pre-restore checkpoint{" "}
                            <span className="font-mono">
                              {String(item.error.fields["pre_restore_checkpoint_id"])}
                            </span>{" "}
                            captured before the failure
                          </SurfaceNote>
                        ) : item.pre_restore !== null ? (
                          <SurfaceNote>
                            pre-restore checkpoint{" "}
                            <span className="font-mono">{item.pre_restore.id}</span>{" "}
                            captured before the failure
                          </SurfaceNote>
                        ) : null}
                      </div>
                    )}
                  </div>
                ))}
                {result.error !== null ? (
                  <SurfaceNote tone="warning">
                    {pluginErrorLabel(result.error.kind)} — {result.error.message}
                  </SurfaceNote>
                ) : null}
                <AutoCapturesNote report={result.auto_captures} />
              </div>
            ) : null}

            {canForce ? (
              <div className="flex flex-col gap-1.5">
                <SurfaceNote tone="warning">
                  Forcing bypasses the shared-worktree isolation check for
                  every member — other panes may be editing these worktrees.
                  Retrying re-runs the whole group, including repos that
                  already restored.
                </SurfaceNote>
                <div>
                  <Button
                    size="xs"
                    variant="destructive"
                    disabled={busy}
                    onClick={() => void run(true)}
                  >
                    {busy ? "Restoring…" : "Retry group with --force"}
                  </Button>
                </div>
              </div>
            ) : null}
          </div>
        </DialogPanel>

        <DialogFooter>
          <Button size="sm" variant="ghost" onClick={close}>
            {result !== null ? "Done" : "Cancel"}
          </Button>
          {result === null ? (
            <Button
              size="sm"
              variant="destructive"
              disabled={busy}
              onClick={() => void run(false)}
            >
              {busy ? "Restoring…" : "Restore group"}
            </Button>
          ) : null}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/* ------------------------------ detail --------------------------------- */

function CheckpointDetail({
  machine,
  io,
  entry,
  defaultRestoreOpen = false,
  canDelete,
  canPlan,
  canRestore,
  canRestoreGroup,
  onRequestDelete,
  onRestored,
  onSelectCheckpoint,
  onRestoreGroup,
}: {
  machine: string;
  io: CheckpointsSurfaceIo;
  entry: CheckpointEntry;
  /** Fixture-only seed: mount the restore dialog already open. */
  defaultRestoreOpen?: boolean;
  canDelete: boolean;
  canPlan: boolean;
  canRestore: boolean;
  canRestoreGroup: boolean;
  onRequestDelete: (entry: CheckpointEntry) => void;
  onRestored: () => void;
  onSelectCheckpoint: (id: string) => void;
  onRestoreGroup: (entry: CheckpointEntry) => void;
}) {
  const [show, setShow] = useState<CheckpointShowResult | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [restoreOpen, setRestoreOpen] = useState(defaultRestoreOpen);

  useEffect(() => {
    setShow(null);
    setError(null);
    setLoading(true);
    io.fetchCheckpointShow(machine, entry.id)
      .then(setShow)
      .catch((err: unknown) => {
        setShow(null);
        setError(checkpointsErrorText(err));
      })
      .finally(() => setLoading(false));
  }, [machine, entry.id, io]);

  const refMissing = show !== null && show.ref !== null && !show.ref.exists;

  return (
    <div className="flex min-w-0 flex-col gap-2">
      <div className="flex items-center gap-2">
        <span className="min-w-0 flex-1 truncate font-mono text-2xs">
          {entry.id}
        </span>
        {canRestore === true ? (
          <Button size="xs" variant="secondary" onClick={() => setRestoreOpen(true)}>
            Restore…
          </Button>
        ) : null}
        {entry.group_id !== null && canRestoreGroup === true ? (
          <Button
            size="xs"
            variant="secondary"
            onClick={() => onRestoreGroup(entry)}
          >
            Restore group…
          </Button>
        ) : null}
        {canRestore === false ? (
          <span className="text-2xs text-muted-foreground">{UNSUPPORTED_TEXT} (restore)</span>
        ) : null}
        {canDelete === true ? (
          <Button
            size="xs"
            variant="secondary"
            onClick={() => onRequestDelete(entry)}
          >
            Delete…
          </Button>
        ) : null}
        {canDelete === false ? (
          <span className="text-2xs text-muted-foreground">{UNSUPPORTED_TEXT} (delete)</span>
        ) : null}
      </div>
      <dl className="flex flex-col gap-1 text-xs">
        <div className="flex gap-2">
          <dt className="w-16 shrink-0 text-muted-foreground">repo</dt>
          <dd className="min-w-0 flex-1 truncate font-mono">
            <Tooltip>
              <TooltipTrigger render={<span className="block truncate" />}>
                {entry.repo_root}
              </TooltipTrigger>
              <TooltipPopup side="bottom" className="max-w-96 break-all">
                {entry.repo_root}
              </TooltipPopup>
            </Tooltip>
          </dd>
        </div>
        <div className="flex gap-2">
          <dt className="w-16 shrink-0 text-muted-foreground">ref</dt>
          <dd className="min-w-0 flex-1">
            <span className="font-mono">{entry.ref}</span>
            {show?.ref !== null && show?.ref !== undefined ? (
              show.ref.exists ? (
                <StatusBadge size="sm" status="ok" className="ml-1.5">
                  exists
                </StatusBadge>
              ) : (
                <StatusBadge size="sm" status="warning" className="ml-1.5">
                  ref missing
                </StatusBadge>
              )
            ) : null}
          </dd>
        </div>
        <div className="flex gap-2">
          <dt className="w-16 shrink-0 text-muted-foreground">commit</dt>
          <dd className="min-w-0 flex-1 truncate font-mono">{entry.commit}</dd>
        </div>
        <div className="flex gap-2">
          <dt className="w-16 shrink-0 text-muted-foreground">head</dt>
          <dd className="min-w-0 flex-1 truncate font-mono">
            {entry.head_sha}
            {entry.branch !== null ? ` (${entry.branch})` : " (detached)"}
          </dd>
        </div>
        <div className="flex gap-2">
          <dt className="w-16 shrink-0 text-muted-foreground">created</dt>
          <dd className="min-w-0 flex-1">{formatTime(entry.created_at)}</dd>
        </div>
        <div className="flex gap-2">
          <dt className="w-16 shrink-0 text-muted-foreground">kind</dt>
          <dd className="min-w-0 flex-1">
            <KindBadge kind={entry.kind} />
          </dd>
        </div>
        {entry.group_id !== null ? (
          <div className="flex gap-2">
            <dt className="w-16 shrink-0 text-muted-foreground">group</dt>
            <dd className="min-w-0 flex-1">
              <span className="font-mono">{entry.group_id}</span>
            </dd>
          </div>
        ) : null}
        {entry.label !== null ? (
          <div className="flex gap-2">
            <dt className="w-16 shrink-0 text-muted-foreground">label</dt>
            <dd className="min-w-0 flex-1">{entry.label}</dd>
          </div>
        ) : null}
      </dl>

      <AutoCapturesNote report={show?.auto_captures} />

      {refMissing ? (
        <SurfaceNote tone="warning">
          The hidden ref no longer exists — the state entry is still shown
          honestly; the checkpoint payload may be gone.
        </SurfaceNote>
      ) : null}

      {loading ? (
        <SurfaceLoadingRows label="Loading checkpoint" rows={3} />
      ) : error !== null ? (
        <SurfaceNote tone="error">checkpoint unavailable: {error}</SurfaceNote>
      ) : show !== null ? (
        <>
          {show.summary !== null ? (
            <>
              <SurfaceGroupHeader
                title="Stat"
                actions={show.summary.truncated ? <span className="text-2xs">(truncated)</span> : null}
              />
              <pre className="max-h-40 overflow-auto rounded-md border border-border bg-muted/40 p-2 font-mono text-2xs whitespace-pre-wrap break-all">
                {show.summary.output}
              </pre>
            </>
          ) : show.summary_error !== null ? (
            <SurfaceNote tone="error">stat unavailable: {show.summary_error}</SurfaceNote>
          ) : null}
          {entry.files_summary !== null ? (
            <>
              <SurfaceGroupHeader
                title="Changed files"
                actions={entry.files_summary_truncated ? <span className="text-2xs">(truncated)</span> : null}
              />
              <pre className="max-h-32 overflow-auto rounded-md border border-border bg-muted/40 p-2 font-mono text-2xs whitespace-pre-wrap break-all">
                {entry.files_summary}
              </pre>
            </>
          ) : null}
          {entry.submodules.length > 0 ? (
            <SurfaceNote>
              submodule gitlinks recorded (worktree contents not captured):{" "}
              {entry.submodules.join(", ")}
            </SurfaceNote>
          ) : null}
        </>
      ) : null}

      {canPlan === false ? (
        <SurfaceNote>{UNSUPPORTED_TEXT} (plan)</SurfaceNote>
      ) : null}

      {restoreOpen ? (
        <RestoreDialog
          machine={machine}
          io={io}
          entry={entry}
          onClose={() => setRestoreOpen(false)}
          onRestored={onRestored}
          onSelectCheckpoint={onSelectCheckpoint}
        />
      ) : null}
    </div>
  );
}

/* --------------------------------- diff --------------------------------- */

function DiffPane({
  machine,
  io,
  entries,
  defaultA,
}: {
  machine: string;
  io: CheckpointsSurfaceIo;
  entries: CheckpointEntry[];
  defaultA: string | null;
}) {
  const [sideA, setSideA] = useState<string>(defaultA ?? "HEAD");
  const [sideB, setSideB] = useState<string>("HEAD");
  const [result, setResult] = useState<CheckpointDiffResult | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setSideA(defaultA ?? "HEAD");
    setSideB("HEAD");
    setResult(null);
    setError(null);
  }, [defaultA]);

  const options = useMemo(() => {
    const head = { value: "HEAD", label: "HEAD" };
    const checkpoints = entries.map((e) => ({
      value: e.id,
      label: checkpointTitle(e),
    }));
    return [head, ...checkpoints];
  }, [entries]);

  const compare = async () => {
    setLoading(true);
    setError(null);
    setResult(null);
    try {
      setResult(await io.fetchCheckpointDiff(machine, sideA, sideB));
    } catch (err: unknown) {
      setError(checkpointsErrorText(err));
    } finally {
      setLoading(false);
    }
  };

  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-col gap-2 @sm:flex-row @sm:items-end">
        <div className="flex min-w-0 flex-1 flex-col gap-1">
          <Label>A</Label>
          <Select value={sideA} onValueChange={(v) => setSideA(v ?? "HEAD")}>
            <SelectTrigger aria-label="Diff side A">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {options.map((o) => (
                <SelectItem key={o.value} value={o.value}>
                  {o.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <span className="pb-1.5 text-xs text-muted-foreground">→</span>
        <div className="flex min-w-0 flex-1 flex-col gap-1">
          <Label>B</Label>
          <Select value={sideB} onValueChange={(v) => setSideB(v ?? "HEAD")}>
            <SelectTrigger aria-label="Diff side B">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {options.map((o) => (
                <SelectItem key={o.value} value={o.value}>
                  {o.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <Button
          size="xs"
          variant="secondary"
          className="shrink-0"
          disabled={loading || sideA === sideB}
          onClick={() => void compare()}
        >
          {loading ? "Comparing…" : "Compare"}
        </Button>
      </div>
      {sideA === sideB ? (
        <SurfaceNote>pick two different sides</SurfaceNote>
      ) : null}
      {error !== null ? <SurfaceNote tone="error">diff unavailable: {error}</SurfaceNote> : null}
      {result !== null ? (
        <>
          {result.truncated ? (
            <SurfaceNote>
              patch truncated at {result.bytes} bytes — narrow the selection or raise
              --max-bytes via the CLI for the full diff
            </SurfaceNote>
          ) : null}
          <pre className="max-h-56 overflow-auto rounded-md border border-border bg-muted/40 p-2 font-mono text-2xs whitespace-pre-wrap break-all">
            {result.patch === "" ? "(empty diff)" : result.patch}
          </pre>
          <AutoCapturesNote report={result.auto_captures} />
        </>
      ) : null}
    </div>
  );
}

/* -------------------------------- dialog -------------------------------- */

/* ----------------------------- maintenance ----------------------------- */

/** Bounded id/ref list render — shows first N entries then a "+M more". */
function IdList({ ids, mono = true }: { ids: string[]; mono?: boolean }) {
  if (ids.length === 0) return <span className="text-muted-foreground">none</span>;
  const shown = ids.slice(0, 8);
  return (
    <span className={mono ? "font-mono" : undefined}>
      {shown.join(", ")}
      {ids.length > shown.length ? ` … +${ids.length - shown.length} more` : ""}
    </span>
  );
}

function UnreachableRepos({
  repos,
}: {
  repos: { repo_root: string; kind: string; message: string }[];
}) {
  if (repos.length === 0) return null;
  return (
    <div className="flex flex-col gap-0.5">
      <SurfaceGroupHeader title="Unreachable (state untouched)" />
      {repos.map((repo) => (
        <SurfaceNote key={repo.repo_root}>
          <span className="font-mono">{repo.repo_root}</span> —{" "}
          {pluginErrorLabel(repo.kind !== "" ? repo.kind : "git_error")}:{" "}
          {repo.message}
        </SurfaceNote>
      ))}
    </div>
  );
}

function GcReportView({ result }: { result: CheckpointGcResult }) {
  return (
    <div className="flex flex-col gap-1.5 rounded-md border border-border/60 bg-muted/30 p-2 text-xs">
      <div className="flex flex-wrap items-center gap-2">
        <StatusBadge size="sm" status={result.dry_run ? "info" : "neutral"}>
          {result.dry_run ? "dry-run preview" : "executed"}
        </StatusBadge>
        <span className="text-muted-foreground">
          {result.ok
            ? "ok"
            : result.error !== null
              ? `${pluginErrorLabel(result.error.kind)} — ${result.error.message}`
              : "not ok"}
        </span>
      </div>
      {result.policy !== null ? (
        <div className="text-muted-foreground">
          policy: max-count {result.policy.max_count} · max-age-days{" "}
          {result.policy.max_age_days} · pre-restore protect-days{" "}
          {result.policy.pre_restore_protect_days}
        </div>
      ) : null}
      {result.repos.map((repo) => {
        const evicted = result.dry_run ? repo.would_delete : repo.deleted;
        return (
          <div key={repo.repo_root} className="flex flex-col gap-0.5">
            <div className="font-mono">
              {repo.repo_root}{" "}
              <span className="text-muted-foreground">
                ({repo.evaluated} evaluated · {repo.kept} kept
                {repo.protected_ids.length > 0
                  ? ` · ${repo.protected_ids.length} protected`
                  : ""}
                {evicted !== null && evicted.length > 0
                  ? ` · ${evicted.length} ${result.dry_run ? "would delete" : "deleted"}`
                  : ""}
                )
              </span>
            </div>
            {evicted !== null && evicted.length > 0 ? (
              <div className="pl-3 text-muted-foreground">
                {result.dry_run ? "would delete: " : "deleted: "}
                <IdList ids={evicted} />
              </div>
            ) : null}
            {repo.errors.length > 0 ? (
              <div className="pl-3 text-destructive">
                {repo.errors.map((e) => `${e.id}: ${e.message}`).join("; ")}
              </div>
            ) : null}
          </div>
        );
      })}
      <UnreachableRepos repos={result.unreachable} />
      <div className="text-muted-foreground">
        totals: {result.totals.evaluated} evaluated ·{" "}
        {result.dry_run
          ? `${result.totals.would_delete ?? 0} would delete`
          : `${result.totals.deleted ?? 0} deleted`}{" "}
        · {result.totals.protected} protected · {result.totals.kept} kept ·{" "}
        {result.totals.errors} errors
      </div>
      <AutoCapturesNote report={result.auto_captures} />
    </div>
  );
}

function PruneReportView({ result }: { result: CheckpointPruneResult }) {
  return (
    <div className="flex flex-col gap-1.5 rounded-md border border-border/60 bg-muted/30 p-2 text-xs">
      <div className="flex flex-wrap items-center gap-2">
        <StatusBadge size="sm" status={result.dry_run ? "info" : "neutral"}>
          {result.dry_run ? "dry-run preview" : "executed"}
        </StatusBadge>
        <span className="text-muted-foreground">
          {result.ok
            ? "ok"
            : result.error !== null
              ? `${pluginErrorLabel(result.error.kind)} — ${result.error.message}`
              : "not ok"}
        </span>
      </div>
      {result.repos.map((repo) => (
        <div key={repo.repo_root} className="flex flex-col gap-0.5">
          <div className="font-mono">
            {repo.repo_root}{" "}
            <span className="text-muted-foreground">
              ({repo.scanned} refs scanned · {repo.orphans.length} orphans
              {repo.deleted !== null ? ` · ${repo.deleted.length} deleted` : ""})
            </span>
          </div>
          {repo.orphans.length > 0 ? (
            <div className="pl-3 text-muted-foreground">
              {result.dry_run ? "orphan refs: " : "deleted refs: "}
              <IdList ids={result.dry_run ? repo.orphans : (repo.deleted ?? [])} />
            </div>
          ) : null}
          {repo.errors.length > 0 ? (
            <div className="pl-3 text-destructive">
              {repo.errors.map((e) => `${e.ref}: ${e.message}`).join("; ")}
            </div>
          ) : null}
        </div>
      ))}
      <UnreachableRepos repos={result.unreachable} />
      <div className="text-muted-foreground">
        totals: {result.totals.scanned} scanned · {result.totals.orphans} orphans
        · {result.dry_run
          ? `${result.totals.would_delete ?? 0} would delete`
          : `${result.totals.deleted ?? 0} deleted`}{" "}
        · {result.totals.errors} errors
      </div>
      <AutoCapturesNote report={result.auto_captures} />
    </div>
  );
}

/** Parse a positive-integer policy field; undefined = unset. */
function policyInt(raw: string): number | undefined | null {
  const trimmed = raw.trim();
  if (trimmed === "") return undefined;
  const value = Number(trimmed);
  return Number.isInteger(value) && value > 0 ? value : null;
}

/**
 * `gc` section — bounded retention. Execution is gated on a fresh
 * dry-run preview of the SAME parameters: the execute button stays
 * disabled until "Preview" runs, and any parameter edit invalidates
 * the preview (params are compared, not assumed).
 */
function GcSection({ machine, io }: { machine: string; io: CheckpointsSurfaceIo }) {
  const [repo, setRepo] = useState("");
  const [maxCount, setMaxCount] = useState("");
  const [maxAgeDays, setMaxAgeDays] = useState("");
  const [protectDays, setProtectDays] = useState("");
  const [busy, setBusy] = useState<"preview" | "run" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [preview, setPreview] = useState<CheckpointGcResult | null>(null);
  const [previewParams, setPreviewParams] = useState<string | null>(null);
  const [executed, setExecuted] = useState<CheckpointGcResult | null>(null);

  const parsed = {
    repo: repo.trim() === "" ? undefined : repo.trim(),
    maxCount: policyInt(maxCount),
    maxAgeDays: policyInt(maxAgeDays),
    protectDays: policyInt(protectDays),
  };
  const paramsValid =
    parsed.maxCount !== null &&
    parsed.maxAgeDays !== null &&
    parsed.protectDays !== null;
  const paramsKey = JSON.stringify(parsed);
  const canRun = preview !== null && previewParams === paramsKey;

  const run = async (dryRun: boolean) => {
    if (!paramsValid) return;
    setBusy(dryRun ? "preview" : "run");
    setError(null);
    try {
      const result = await io.fetchCheckpointsGc(machine, {
        repo: parsed.repo,
        dryRun,
        maxCount: parsed.maxCount ?? undefined,
        maxAgeDays: parsed.maxAgeDays ?? undefined,
        protectDays: parsed.protectDays ?? undefined,
      });
      if (dryRun) {
        setPreview(result);
        setPreviewParams(paramsKey);
      } else {
        setExecuted(result);
        // Executed — the preview is consumed; a new preview is required
        // before another run.
        setPreview(null);
        setPreviewParams(null);
      }
    } catch (err: unknown) {
      setError(checkpointsErrorText(err));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="flex flex-col gap-2">
      <SurfaceNote>
        Evicts entries beyond max-count (newest first) and older than
        max-age-days; recent pre-restore entries stay protected. Empty
        fields use plugin defaults (50 / 30d / 7d).
      </SurfaceNote>
      <div className="grid gap-2 sm:grid-cols-2">
        <div className="flex flex-col gap-1 sm:col-span-2">
          <Label>Repo scope (optional — empty = every repo known to state)</Label>
          <Input
            size="sm"
            font="mono"
            value={repo}
            onChange={(e) => setRepo(e.target.value)}
            placeholder="path/inside/repo"
          />
        </div>
        <div className="flex flex-col gap-1">
          <Label>Max count</Label>
          <Input
            size="sm"
            inputMode="numeric"
            value={maxCount}
            onChange={(e) => setMaxCount(e.target.value)}
            placeholder="50"
          />
        </div>
        <div className="flex flex-col gap-1">
          <Label>Max age (days)</Label>
          <Input
            size="sm"
            inputMode="numeric"
            value={maxAgeDays}
            onChange={(e) => setMaxAgeDays(e.target.value)}
            placeholder="30"
          />
        </div>
        <div className="flex flex-col gap-1 sm:col-span-2">
          <Label>Pre-restore protect (days)</Label>
          <Input
            size="sm"
            inputMode="numeric"
            value={protectDays}
            onChange={(e) => setProtectDays(e.target.value)}
            placeholder="7"
          />
        </div>
      </div>
      {!paramsValid ? (
        <SurfaceNote tone="error">
          policy values must be positive integers
        </SurfaceNote>
      ) : null}
      <div className="flex items-center gap-2">
        <Button
          size="xs"
          variant="secondary"
          disabled={busy !== null || !paramsValid}
          onClick={() => void run(true)}
        >
          {busy === "preview" ? "Previewing…" : "Preview (dry-run)"}
        </Button>
        <Button
          size="xs"
          variant="destructive"
          disabled={busy !== null || !paramsValid || !canRun}
          onClick={() => void run(false)}
        >
          {busy === "run" ? "Running…" : "Run gc"}
        </Button>
        {preview === null && executed === null ? (
          <span className="text-2xs text-muted-foreground">
            a dry-run preview is required before gc can run
          </span>
        ) : null}
      </div>
      <MutationFeedback error={error} notice={null} />
      {preview !== null ? <GcReportView result={preview} /> : null}
      {executed !== null ? <GcReportView result={executed} /> : null}
    </div>
  );
}

/**
 * `prune` section — deletes hidden refs no state entry references.
 * Same mandatory dry-run gate as gc.
 */
function PruneSection({ machine, io }: { machine: string; io: CheckpointsSurfaceIo }) {
  const [repo, setRepo] = useState("");
  const [busy, setBusy] = useState<"preview" | "run" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [preview, setPreview] = useState<CheckpointPruneResult | null>(null);
  const [previewParams, setPreviewParams] = useState<string | null>(null);
  const [executed, setExecuted] = useState<CheckpointPruneResult | null>(null);

  const repoArg = repo.trim() === "" ? undefined : repo.trim();
  const paramsKey = JSON.stringify({ repo: repoArg ?? null });
  const canRun = preview !== null && previewParams === paramsKey;

  const run = async (dryRun: boolean) => {
    setBusy(dryRun ? "preview" : "run");
    setError(null);
    try {
      const result = await io.fetchCheckpointsPrune(machine, {
        repo: repoArg,
        dryRun,
      });
      if (dryRun) {
        setPreview(result);
        setPreviewParams(paramsKey);
      } else {
        setExecuted(result);
        setPreview(null);
        setPreviewParams(null);
      }
    } catch (err: unknown) {
      setError(checkpointsErrorText(err));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="flex flex-col gap-2">
      <SurfaceNote>
        Deletes hidden checkpoint refs that no state entry references.
        Empty repo scope scans every repo known to state.
      </SurfaceNote>
      <div className="flex flex-col gap-1">
        <Label>Repo scope (optional)</Label>
        <Input
          size="sm"
          font="mono"
          value={repo}
          onChange={(e) => setRepo(e.target.value)}
          placeholder="path/inside/repo"
        />
      </div>
      <div className="flex items-center gap-2">
        <Button
          size="xs"
          variant="secondary"
          disabled={busy !== null}
          onClick={() => void run(true)}
        >
          {busy === "preview" ? "Previewing…" : "Preview (dry-run)"}
        </Button>
        <Button
          size="xs"
          variant="destructive"
          disabled={busy !== null || !canRun}
          onClick={() => void run(false)}
        >
          {busy === "run" ? "Running…" : "Run prune"}
        </Button>
        {preview === null && executed === null ? (
          <span className="text-2xs text-muted-foreground">
            a dry-run preview is required before prune can run
          </span>
        ) : null}
      </div>
      <MutationFeedback error={error} notice={null} />
      {preview !== null ? <PruneReportView result={preview} /> : null}
      {executed !== null ? <PruneReportView result={executed} /> : null}
    </div>
  );
}

/** gc/prune maintenance surface — both gated on capability + dry-run. */
function MaintenanceDialog({
  machine,
  io,
  canGc,
  canPrune,
  onClose,
}: {
  machine: string;
  io: CheckpointsSurfaceIo;
  canGc: boolean;
  canPrune: boolean;
  onClose: () => void;
}) {
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-w-2xl">
        <DialogHeader>
          <DialogTitle>Checkpoint maintenance</DialogTitle>
          <DialogDescription>
            Bounded retention and orphan-ref cleanup from the
            rebuildup.checkpoints plugin. Every destructive run requires
            a fresh dry-run preview of the same parameters first.
          </DialogDescription>
        </DialogHeader>
        <DialogPanel>
          <div className="flex flex-col gap-3">
            {canGc ? (
              <SurfaceDetailsSection title="Retention GC">
                <GcSection machine={machine} io={io} />
              </SurfaceDetailsSection>
            ) : null}
            {canPrune ? (
              <SurfaceDetailsSection title="Orphan ref prune">
                <PruneSection machine={machine} io={io} />
              </SurfaceDetailsSection>
            ) : null}
            {!canGc && !canPrune ? (
              <SurfaceNote>{UNSUPPORTED_TEXT} (gc/prune)</SurfaceNote>
            ) : null}
          </div>
        </DialogPanel>
        <DialogFooter>
          <Button size="sm" variant="ghost" onClick={onClose}>
            Close
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

const LIMIT_OPTIONS = [50, 100, 200, 500];

/**
 * Presentational shell shared by the product container and the story
 * fixture: capability probe, create/save forms, filterable checkpoint
 * list, detail + diff column, maintenance footer and the delete /
 * restore / restore-group dialogs. All plugin I/O flows through `io`;
 * `machine` is forwarded to every call verbatim.
 */
export function CheckpointsSurfaceView({
  io,
  machine,
  pane,
  initialSelectedId = null,
  initialMaintenanceOpen = false,
  initialConfirmDelete = null,
  initialRestoreOpen = false,
  initialRestoreGroup = null,
}: {
  io: CheckpointsSurfaceIo;
  machine: string;
  pane?: PaneInfo | null;
  /** Fixture-only seeds for the internal selection/maintenance/dialog
   * state; the product container leaves all at their defaults. */
  initialSelectedId?: string | null;
  initialMaintenanceOpen?: boolean;
  initialConfirmDelete?: CheckpointEntry | null;
  initialRestoreOpen?: boolean;
  initialRestoreGroup?: { groupId: string; members: CheckpointEntry[] } | null;
}) {
  const [cap, setCap] = useState<CheckpointsCapability | null | undefined>(undefined);
  const [repoDraft, setRepoDraft] = useState("");
  const [repoFilter, setRepoFilter] = useState("");
  const [groupDraft, setGroupDraft] = useState("");
  const [groupFilter, setGroupFilter] = useState("");
  const [limit, setLimit] = useState(100);
  const [listResult, setListResult] = useState<CheckpointsListResult | null>(null);
  const [listLoading, setListLoading] = useState(false);
  const [listError, setListError] = useState<string | null>(null);
  const [refreshKey, setRefreshKey] = useState(0);
  const [selectedId, setSelectedId] = useState<string | null>(initialSelectedId);
  const [confirmDelete, setConfirmDelete] = useState<CheckpointEntry | null>(
    initialConfirmDelete,
  );
  const [restoreGroup, setRestoreGroup] = useState<{
    groupId: string;
    members: CheckpointEntry[];
  } | null>(initialRestoreGroup);
  const [maintenanceOpen, setMaintenanceOpen] = useState(initialMaintenanceOpen);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const [deleteNotice, setDeleteNotice] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    io.checkpointsCapability(machine).then((next) => {
      if (!cancelled) setCap(next);
    });
    return () => {
      cancelled = true;
    };
  }, [machine, io]);

  const listSupported = supports(cap, "list");
  const canCreate = supportsMutation(cap, "create");
  const canSave = supportsMutation(cap, "save");
  const canDelete = supportsMutation(cap, "delete");
  const canRestore = supportsMutation(cap, "restore");
  const canRestoreGroup = supportsMutation(cap, "restore-group");
  const canGc = supportsMutation(cap, "gc");
  const canPrune = supportsMutation(cap, "prune");
  const canPlan = supports(cap, "plan");

  const loadList = useCallback(() => {
    setListLoading(true);
    setListError(null);
    io.fetchCheckpointsList(machine, {
      repo: repoFilter.trim() === "" ? undefined : repoFilter.trim(),
      group: groupFilter.trim() === "" ? undefined : groupFilter.trim(),
      limit,
    })
      .then(setListResult)
      .catch((err: unknown) => {
        setListResult(null);
        setListError(checkpointsErrorText(err));
      })
      .finally(() => setListLoading(false));
    // repoFilter/groupFilter/limit are applied values; refreshKey forces a reload.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [machine, repoFilter, groupFilter, limit, refreshKey, io]);

  useEffect(() => {
    if (listSupported === true) loadList();
  }, [listSupported, loadList]);

  const refreshAll = useCallback(() => {
    setRefreshKey((k) => k + 1);
    setSelectedId(null);
  }, []);

  const selectedEntry = useMemo(
    () => listResult?.checkpoints.find((e) => e.id === selectedId) ?? null,
    [listResult, selectedId],
  );

  const removeCheckpoint = useCallback(
    async (entry: CheckpointEntry) => {
      setDeleteBusy(true);
      setDeleteError(null);
      setDeleteNotice(null);
      try {
        const result = await io.deleteCheckpoint(machine, entry.id);
        // Idempotent outcome is shown verbatim — ref_existed:false plus
        // warnings when the hidden ref was already gone.
        const warnings =
          result.warnings.length > 0 ? ` — ${result.warnings.join("; ")}` : "";
        setDeleteNotice(
          (result.ref_existed
            ? `deleted ${result.id}`
            : `removed ${result.id} (ref already gone)${warnings}`) +
            describeAutoCaptures(result.auto_captures),
        );
        setConfirmDelete(null);
        setSelectedId(null);
        refreshAll();
      } catch (err: unknown) {
        setDeleteError(checkpointsErrorText(err));
        setConfirmDelete(null);
      } finally {
        setDeleteBusy(false);
      }
    },
    [machine, refreshAll, io],
  );

  return (
    <div className="flex h-full min-h-0 flex-col">
      {/* @container: the panel/sheet width drives the two-column split
          below via container queries, not the window width (issue
          #480). */}
      <DialogPanel className="@container" scrollAreaClassName="min-h-0 flex-1">
        <p className="text-xs text-muted-foreground">
          Worktree checkpoints from the rebuildup.checkpoints plugin —
          synthetic commits under hidden git refs. Capture never touches
          your index or staging area; restore previews changes first and
          always keeps a pre-restore checkpoint.
        </p>
        {cap === null ? (
          <Empty>
            <EmptyHeader>
              <EmptyTitle>Checkpoints plugin unavailable</EmptyTitle>
              <EmptyDescription>
                Install or enable rebuildup.checkpoints on this host and
                reopen.
              </EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : cap === undefined ? (
          <SurfaceLoadingRows label="Checking plugin capabilities" rows={4} />
        ) : (
          // Two columns only once the panel is wide enough for the
          // detail/diff column to stay readable; below @2xl the
          // sections stack so the Diff selectors never collapse to
          // slivers (issue #480).
          <div className="grid gap-4 @2xl:grid-cols-2">
            <div className="flex min-w-0 flex-col gap-4">
              <SurfaceDetailsSection title="New checkpoint">
                <CreateForm
                  machine={machine}
                  io={io}
                  pane={pane ?? null}
                  canCreate={canCreate === true}
                  onCreated={refreshAll}
                />
              </SurfaceDetailsSection>
              <SurfaceDetailsSection title="Save group">
                <SaveGroupForm
                  machine={machine}
                  io={io}
                  pane={pane ?? null}
                  canSave={canSave === true}
                  onSaved={refreshAll}
                />
              </SurfaceDetailsSection>
              <SurfaceDetailsSection
                title="Checkpoints"
                count={listResult?.count}
                actions={
                  <Button
                    size="icon-xs"
                    variant="ghost"
                    aria-label="Refresh checkpoints"
                    onClick={() => {
                      setRepoFilter(repoDraft);
                      setGroupFilter(groupDraft);
                      setRefreshKey((k) => k + 1);
                    }}
                    disabled={listLoading}
                  >
                    <RefreshIcon refreshing={listLoading} />
                  </Button>
                }
              >
                {/* flex-wrap: the repo filter is w-full, so without wrap
                    the group/limit/refresh controls clipped mid-label in
                    a narrow dock ("Filter by r", "1." — issue #417
                    Windows leg). Controls now stack onto the next line. */}
                <div className="flex flex-wrap items-center gap-2">
                  <Input
                    size="sm"
                    value={repoDraft}
                    onChange={(e) => setRepoDraft(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        setRepoFilter(repoDraft);
                        setRefreshKey((k) => k + 1);
                      }
                    }}
                    placeholder="Filter by repo path (empty = all)"
                    font="mono"
                    aria-label="Filter checkpoints by repo path"
                  />
                  <Input
                    size="sm"
                    value={groupDraft}
                    onChange={(e) => setGroupDraft(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        setGroupFilter(groupDraft);
                        setRefreshKey((k) => k + 1);
                      }
                    }}
                    placeholder="Filter by group id (empty = all)"
                    font="mono"
                    aria-label="Filter checkpoints by group id"
                    className="w-36"
                  />
                  <Select
                    value={String(limit)}
                    onValueChange={(v) => {
                      const next = Number(v);
                      if (Number.isInteger(next) && next > 0) setLimit(next);
                    }}
                  >
                    <SelectTrigger aria-label="Checkpoint list limit" className="w-24">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {LIMIT_OPTIONS.map((n) => (
                        <SelectItem key={n} value={String(n)}>
                          {n}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>

                {/* The list command itself drains pending auto-captures;
                    surface its report until the next fetch replaces it. */}
                <AutoCapturesNote report={listResult?.auto_captures} />
                {listLoading && listResult === null ? (
                  <SurfaceLoadingRows label="Loading checkpoints" rows={5} />
                ) : listError !== null ? (
                  <SurfaceNote tone="error">checkpoints unavailable: {listError}</SurfaceNote>
                ) : listResult !== null && listResult.checkpoints.length === 0 ? (
                  <SurfaceEmpty title="No checkpoints recorded" className="py-6" />
                ) : (
                  <CheckpointList
                    result={listResult}
                    selectedId={selectedId}
                    onSelect={setSelectedId}
                  />
                )}
              </SurfaceDetailsSection>
            </div>

            <div className="flex min-w-0 flex-col gap-4 border-t border-border/60 pt-4 @2xl:border-l @2xl:border-t-0 @2xl:pl-4 @2xl:pt-0">
              <SurfaceDetailsSection
                title={selectedEntry !== null ? checkpointTitle(selectedEntry) : "Checkpoint"}
              >
                {selectedEntry !== null ? (
                  <CheckpointDetail
                    machine={machine}
                    io={io}
                    entry={selectedEntry}
                    defaultRestoreOpen={initialRestoreOpen}
                    canDelete={canDelete === true}
                    canPlan={canPlan === true}
                    canRestore={canRestore === true}
                    canRestoreGroup={canRestoreGroup === true}
                    onRequestDelete={setConfirmDelete}
                    onRestored={refreshAll}
                    onSelectCheckpoint={(id) => {
                      refreshAll();
                      setSelectedId(id);
                    }}
                    onRestoreGroup={(entry) => {
                      if (entry.group_id === null) return;
                      setRestoreGroup({
                        groupId: entry.group_id,
                        members:
                          listResult?.checkpoints.filter(
                            (e) => e.group_id === entry.group_id,
                          ) ?? [entry],
                      });
                    }}
                  />
                ) : (
                  <SurfaceEmpty title="Select a checkpoint to inspect it" className="py-4" />
                )}
              </SurfaceDetailsSection>
              <SurfaceDetailsSection title="Diff">
                <DiffPane
                  machine={machine}
                  io={io}
                  entries={listResult?.checkpoints ?? []}
                  defaultA={selectedEntry?.id ?? null}
                />
              </SurfaceDetailsSection>
            </div>
          </div>
        )}

        <MutationFeedback error={deleteError} notice={deleteNotice} />
      </DialogPanel>

      {(canGc === true || canPrune === true) && cap !== null ? (
        <div className="flex items-center border-t border-border px-4 py-2">
          <Button
            size="sm"
            variant="secondary"
            onClick={() => setMaintenanceOpen(true)}
          >
            Maintenance…
          </Button>
        </div>
      ) : null}

      {maintenanceOpen ? (
        <MaintenanceDialog
          machine={machine}
          io={io}
          canGc={canGc === true}
          canPrune={canPrune === true}
          onClose={() => setMaintenanceOpen(false)}
        />
      ) : null}

      {restoreGroup !== null ? (
        <RestoreGroupDialog
          machine={machine}
          io={io}
          groupId={restoreGroup.groupId}
          members={restoreGroup.members}
          onClose={() => setRestoreGroup(null)}
          onRestored={refreshAll}
        />
      ) : null}

      {/* Delete confirm: removes the state entry always and the hidden
          ref when it still exists — the plugin reports which happened. */}
      <Dialog
        open={confirmDelete !== null}
        onOpenChange={(open) => {
          if (!open) setConfirmDelete(null);
        }}
      >
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle>Delete checkpoint?</DialogTitle>
            <DialogDescription>
              Removes the checkpoint record
              {confirmDelete?.label ? ` "${confirmDelete.label}"` : ""} and its
              hidden ref{" "}
              <span className="font-mono">{confirmDelete?.ref}</span>. The
              worktree itself is untouched.
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              size="sm"
              variant="ghost"
              onClick={() => setConfirmDelete(null)}
            >
              Cancel
            </Button>
            <Button
              size="sm"
              variant="destructive"
              disabled={deleteBusy || confirmDelete === null}
              onClick={() => confirmDelete && void removeCheckpoint(confirmDelete)}
            >
              {deleteBusy ? "Deleting…" : "Delete"}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}

/** Issue #333: docked right-panel surface (was CheckpointsDialog). */
export function CheckpointsSurface({
  machine,
  pane,
}: {
  machine: string;
  pane?: PaneInfo | null;
}) {
  return <CheckpointsSurfaceView io={REAL_CHECKPOINTS_IO} machine={machine} pane={pane ?? null} />;
}

/* ------------------------------ fixture -------------------------------- */

/** One canned plugin-call outcome for the fixture `io` bag. `pending`
 * never settles (real loading branch); `error` rejects with a coded
 * plugin error so `classifyCheckpointsError` runs for real — `fields`
 * carries contract extras (`panes`, `pre_restore_*`) verbatim. */
export interface CheckpointsFixtureCall<T = Record<string, unknown>> {
  result?: T;
  error?: { code: string; detail?: string; fields?: Record<string, unknown> };
  pending?: boolean;
}

/**
 * Fetch spec: either one canned outcome for every call, or a map of
 * per-argument outcomes. `show`/`plan` dispatch on the checkpoint id,
 * `diff` on `"<a>..<b>"`; `"*"` is the fallback key. A spec object is
 * recognised by its `result`/`error`/`pending` keys.
 */
export type CheckpointsFixtureDispatch<T> =
  | CheckpointsFixtureCall<T>
  | Record<string, CheckpointsFixtureCall<T> | undefined>;

/** Serializable `CheckpointsSurfaceIo` — fetches carry their result
 * types; mutations accept a partial record merged over defaults. */
export interface CheckpointsSurfaceIoFixture {
  list?: CheckpointsFixtureCall<CheckpointsListResult>;
  show?: CheckpointsFixtureDispatch<CheckpointShowResult>;
  diff?: CheckpointsFixtureDispatch<CheckpointDiffResult>;
  plan?: CheckpointsFixtureDispatch<CheckpointPlanResult>;
  gc?: CheckpointsFixtureCall<CheckpointGcResult>;
  prune?: CheckpointsFixtureCall<CheckpointPruneResult>;
  create?: CheckpointsFixtureCall<CheckpointCreateResult>;
  save?: CheckpointsFixtureCall<CheckpointSaveResult>;
  restore?: CheckpointsFixtureCall<CheckpointRestoreResult>;
  restoreGroup?: CheckpointsFixtureCall<CheckpointRestoreGroupResult>;
  delete?: CheckpointsFixtureCall<CheckpointDeleteResult>;
}

/** Serializable capability fixture — `commands`/`mutationCommands` are
 * Sets in the domain model; the fixture accepts arrays and normalizes. */
export interface CheckpointsCapabilityFixture {
  contractOk?: boolean;
  contract?: string;
  commands?: string[];
  mutationCommands?: string[];
  readOnly?: boolean;
}

export interface CheckpointsSurfaceFixtureProps {
  /** `null` mounts the repo-path-only create/save forms; default `"pane-1"`. */
  paneId?: string | null;
  /** `undefined` (absent) = still probing, `null` = plugin unavailable. */
  cap?: CheckpointsCapabilityFixture | null;
  /** Checkpoint entries backing the default list/show/plan results and
   * the Diff side selectors when the matching `io` spec is absent. */
  entries?: CheckpointEntry[];
  /** Initially selected checkpoint id — mounts the detail column and
   * fires the `show` fetch. */
  selectedId?: string | null;
  /** Mount the maintenance (gc/prune) dialog open. */
  maintenanceOpen?: boolean;
  /** Mount the delete-confirm dialog open for this checkpoint id. */
  confirmDeleteId?: string | null;
  /** Mount the restore dialog open for the selected checkpoint. */
  restoreId?: string | null;
  /** Mount the restore-group dialog open for this group id; members
   * are the `entries` sharing that `group_id` (falls back to the
   * matching entry alone). */
  restoreGroupId?: string | null;
  io?: CheckpointsSurfaceIoFixture;
}

const FIXTURE_COMMANDS = ["list", "show", "diff", "plan"];
const FIXTURE_MUTATIONS = [
  "create",
  "save",
  "delete",
  "restore",
  "restore-group",
  "gc",
  "prune",
];

function capFromFixture(fix: CheckpointsCapabilityFixture): CheckpointsCapability {
  return {
    contractOk: fix.contractOk ?? true,
    contract: fix.contract ?? "herdr-plugins.checkpoints/v1",
    commands: new Set(fix.commands ?? FIXTURE_COMMANDS),
    mutationCommands: new Set(fix.mutationCommands ?? FIXTURE_MUTATIONS),
    readOnly: fix.readOnly ?? false,
  };
}

const FIXTURE_ENTRY: CheckpointEntry = {
  id: "cp-0001",
  repo_root: "/repo/hoxay",
  repo_key: "hoxay",
  ref: "refs/herdr-plugins/checkpoints/hoxay/cp-0001",
  commit: "0123456789abcdef0123456789abcdef01234567",
  head_sha: "fedcba9876543210fedcba9876543210fedcba98",
  branch: "main",
  // Empty → `formatTime` renders "—" on both legs; a real ISO would
  // hit locale-dependent `toLocaleString` (unreproducible on CPUI,
  // same constraint as the sessions surface fixtures).
  created_at: "",
  label: "before refactor",
  kind: "manual",
  group_id: null,
  files_summary: "M\tsrc/components/plugins/agents/CheckpointsSurface.tsx\nA\tsrc/shell/plugins/activity/checkpoints.ts",
  files_summary_truncated: false,
  submodules: [],
};

const FIXTURE_ENTRIES: CheckpointEntry[] = [FIXTURE_ENTRY];

function fixtureError(spec: {
  code: string;
  detail?: string;
  fields?: Record<string, unknown>;
}): Error & { code: string; fields?: Record<string, unknown> } {
  const err = new Error(spec.detail ?? spec.code) as Error & {
    code: string;
    fields?: Record<string, unknown>;
  };
  err.code = spec.code;
  if (spec.fields !== undefined) err.fields = spec.fields;
  return err;
}

function isCallSpec<T>(
  spec: CheckpointsFixtureDispatch<T> | undefined,
): spec is CheckpointsFixtureCall<T> | undefined {
  if (spec === undefined) return true;
  return "result" in spec || "error" in spec || "pending" in spec;
}

/** Resolve a fetch spec to the canned call for `key` (`"*"` fallback). */
function resolveSpec<T>(
  spec: CheckpointsFixtureDispatch<T> | undefined,
  key: string,
): CheckpointsFixtureCall<T> | undefined {
  if (spec === undefined || isCallSpec(spec)) return spec;
  return spec[key] ?? spec["*"];
}

function runCall<T>(
  spec: CheckpointsFixtureCall<T> | undefined,
  fallback: () => T,
): Promise<T> {
  if (spec?.pending === true) return new Promise<T>(() => {});
  if (spec?.error !== undefined) return Promise.reject(fixtureError(spec.error));
  return Promise.resolve(spec?.result ?? fallback());
}

function defaultList(entries: CheckpointEntry[]): CheckpointsListResult {
  return {
    repo_root: null,
    group: null,
    count: entries.length,
    total: entries.length,
    truncated: false,
    checkpoints: entries,
    auto_captures: null,
    generated_at: "2025-01-01T00:00:00.000Z",
  };
}

function entryFor(entries: CheckpointEntry[], id: string): CheckpointEntry {
  return entries.find((e) => e.id === id) ?? entries[0] ?? FIXTURE_ENTRY;
}

function defaultShow(entry: CheckpointEntry): CheckpointShowResult {
  return {
    checkpoint: entry,
    repo_root: entry.repo_root,
    ref: { name: entry.ref, exists: true, oid: entry.commit },
    summary: {
      output: " src/components/plugins/agents/CheckpointsSurface.tsx | 10 ++\n src/shell/plugins/activity/checkpoints.ts   | 20 ++++",
      truncated: false,
      bytes: 80,
    },
    summary_error: null,
    auto_captures: null,
    generated_at: "2025-01-01T00:00:00.000Z",
  };
}

function defaultDiff(a: string, b: string): CheckpointDiffResult {
  return {
    repo_root: "/repo/hoxay",
    a: { kind: a === "HEAD" ? "head" : "checkpoint", id: a === "HEAD" ? null : a, rev: a === "HEAD" ? "HEAD" : `refs/herdr-plugins/checkpoints/hoxay/${a}`, commit: a === "HEAD" ? null : FIXTURE_ENTRY.commit },
    b: { kind: b === "HEAD" ? "head" : "checkpoint", id: b === "HEAD" ? null : b, rev: b === "HEAD" ? "HEAD" : `refs/herdr-plugins/checkpoints/hoxay/${b}`, commit: b === "HEAD" ? null : FIXTURE_ENTRY.commit },
    patch: "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-old\n+new\n",
    truncated: false,
    bytes: 90,
    auto_captures: null,
    generated_at: "2025-01-01T00:00:00.000Z",
  };
}

function defaultPlan(entry: CheckpointEntry): CheckpointPlanResult {
  return {
    checkpoint: entry,
    repo_root: entry.repo_root,
    commit: entry.commit,
    ref: { name: entry.ref, exists: true, oid: entry.commit },
    files_to_change: 2,
    untracked_to_delete: 0,
    already_matches: false,
    warnings: [],
    auto_captures: null,
    generated_at: "2025-01-01T00:00:00.000Z",
  };
}

function defaultCreate(): CheckpointCreateResult {
  return {
    pane_id: null,
    repo_root: FIXTURE_ENTRY.repo_root,
    checkpoint: { ...FIXTURE_ENTRY, id: "cp-0002", label: null, created_at: "2025-01-02T00:00:00.000Z" },
    warnings: [],
    auto_captures: null,
    generated_at: "2025-01-02T00:00:00.000Z",
  };
}

function defaultSave(): CheckpointSaveResult {
  return {
    ok: true,
    group: "grp-0001",
    total: 1,
    succeeded: 1,
    failed: 0,
    results: [
      { ok: true, repo_root: FIXTURE_ENTRY.repo_root, checkpoint: { ...FIXTURE_ENTRY, id: "cp-0003", group_id: "grp-0001" } },
    ],
    skipped_panes: [],
    error: null,
    auto_captures: null,
    generated_at: "2025-01-02T00:00:00.000Z",
  };
}

function defaultRestore(entryId: string): CheckpointRestoreResult {
  return {
    checkpoint: { ...FIXTURE_ENTRY, id: entryId },
    repo_root: FIXTURE_ENTRY.repo_root,
    restored_commit: FIXTURE_ENTRY.commit,
    pre_restore: {
      id: "cp-pre-1",
      ref: "refs/herdr-plugins/checkpoints/hoxay/cp-pre-1",
      commit: FIXTURE_ENTRY.head_sha,
      label: "pre-restore:cp-0001",
    },
    isolation: "isolated",
    sharing_panes: [],
    clean_passes: 1,
    warnings: [],
    auto_captures: null,
    generated_at: "2025-01-02T00:00:00.000Z",
  };
}

function defaultRestoreGroup(): CheckpointRestoreGroupResult {
  return {
    ok: true,
    group: "grp-0001",
    total: 1,
    succeeded: 1,
    failed: 0,
    results: [
      {
        ok: true,
        id: FIXTURE_ENTRY.id,
        repo_root: FIXTURE_ENTRY.repo_root,
        checkpoint: FIXTURE_ENTRY,
        restored_commit: FIXTURE_ENTRY.commit,
        pre_restore: {
          id: "cp-pre-1",
          ref: "refs/herdr-plugins/checkpoints/hoxay/cp-pre-1",
          commit: FIXTURE_ENTRY.head_sha,
          label: "pre-restore:cp-0001",
        },
        isolation: "isolated",
        sharing_panes: [],
        clean_passes: 1,
        warnings: [],
      },
    ],
    error: null,
    auto_captures: null,
    generated_at: "2025-01-02T00:00:00.000Z",
  };
}

function defaultGc(): CheckpointGcResult {
  return {
    ok: true,
    dry_run: true,
    policy: { max_count: 50, max_age_days: 30, pre_restore_protect_days: 7 },
    repos: [
      {
        repo_root: FIXTURE_ENTRY.repo_root,
        evaluated: 3,
        deleted: null,
        would_delete: [],
        protected_ids: [],
        kept: 3,
        errors: [],
      },
    ],
    unreachable: [],
    totals: { evaluated: 3, deleted: null, would_delete: 0, protected: 0, kept: 3, errors: 0 },
    error: null,
    auto_captures: null,
    generated_at: "2025-01-02T00:00:00.000Z",
  };
}

function defaultPrune(): CheckpointPruneResult {
  return {
    ok: true,
    dry_run: true,
    repos: [
      {
        repo_root: FIXTURE_ENTRY.repo_root,
        scanned: 5,
        orphans: [],
        deleted: null,
        errors: [],
      },
    ],
    unreachable: [],
    totals: { scanned: 5, orphans: 0, deleted: null, would_delete: 0, errors: 0 },
    error: null,
    auto_captures: null,
    generated_at: "2025-01-02T00:00:00.000Z",
  };
}

function defaultDelete(id: string): CheckpointDeleteResult {
  return {
    id,
    ref: `refs/herdr-plugins/checkpoints/hoxay/${id}`,
    ref_existed: true,
    warnings: [],
    auto_captures: null,
    generated_at: "2025-01-02T00:00:00.000Z",
  };
}

function fixtureIo(
  spec: CheckpointsSurfaceIoFixture = {},
  entries: CheckpointEntry[] = FIXTURE_ENTRIES,
  capability?: CheckpointsCapability | null,
): CheckpointsSurfaceIo {
  return {
    // `cap === undefined` keeps the probe pending forever so the
    // "Checking plugin capabilities" branch stays mounted.
    checkpointsCapability: () =>
      capability === undefined
        ? new Promise<CheckpointsCapability | null>(() => {})
        : Promise.resolve(capability),
    fetchCheckpointsList: () =>
      runCall(spec.list, () => defaultList(entries)),
    fetchCheckpointShow: (_machine, id) =>
      runCall(resolveSpec(spec.show, id), () => defaultShow(entryFor(entries, id))),
    fetchCheckpointDiff: (_machine, a, b) =>
      runCall(resolveSpec(spec.diff, `${a}..${b}`), () => defaultDiff(a, b)),
    fetchCheckpointPlan: (_machine, id) =>
      runCall(resolveSpec(spec.plan, id), () => defaultPlan(entryFor(entries, id))),
    fetchCheckpointsGc: () => runCall(spec.gc, defaultGc),
    fetchCheckpointsPrune: () => runCall(spec.prune, defaultPrune),
    createCheckpoint: () => runCall(spec.create, defaultCreate),
    saveCheckpoints: () => runCall(spec.save, defaultSave),
    restoreCheckpoint: (_machine, id) =>
      runCall(spec.restore, () => defaultRestore(id)),
    restoreCheckpointGroup: () => runCall(spec.restoreGroup, defaultRestoreGroup),
    deleteCheckpoint: (_machine, id) => runCall(spec.delete, () => defaultDelete(id)),
  };
}

function fixturePane(paneId: string): PaneInfo {
  return {
    agent_status: "idle",
    focused: true,
    pane_id: paneId,
    revision: 0,
    tab_id: "tab-1",
    terminal_id: "term-1",
    workspace_id: "ws-1",
  };
}

/**
 * Fixture wrapper — mounts `CheckpointsSurfaceView` with a prop-driven
 * capability and a canned `CheckpointsSurfaceIo`, so every branch
 * (probing, unavailable, unsupported commands, list loading/error/
 * empty/ready, per-id show/plan/diff, and every mutation incl. partial
 * group reports) renders the real view tree without `plugin_call`.
 * Local dialog/selection state mirrors the product container.
 */
export function CheckpointsSurfaceFixture({
  paneId = "pane-1",
  cap,
  entries = FIXTURE_ENTRIES,
  selectedId = null,
  maintenanceOpen = false,
  confirmDeleteId = null,
  restoreId = null,
  restoreGroupId = null,
  io: ioSpec,
}: CheckpointsSurfaceFixtureProps) {
  const capability = useMemo(
    () => (cap === undefined ? undefined : cap === null ? null : capFromFixture(cap)),
    [cap],
  );
  const pane = paneId === null ? null : fixturePane(paneId);
  const io = useMemo(
    () => fixtureIo(ioSpec, entries, capability),
    [ioSpec, entries, capability],
  );
  const machine = "fixture";
  const confirmDelete =
    confirmDeleteId === null ? null : entryFor(entries, confirmDeleteId);
  const restoreGroupMembers =
    restoreGroupId === null
      ? []
      : entries.filter((e) => e.group_id === restoreGroupId);
  const restoreGroup =
    restoreGroupId === null
      ? null
      : {
          groupId: restoreGroupId,
          members:
            restoreGroupMembers.length > 0
              ? restoreGroupMembers
              : [entryFor(entries, restoreGroupId)],
        };

  return (
    <CheckpointsSurfaceView
      io={io}
      machine={machine}
      pane={pane}
      initialSelectedId={selectedId}
      initialMaintenanceOpen={maintenanceOpen}
      initialConfirmDelete={confirmDelete}
      initialRestoreOpen={restoreId !== null}
      initialRestoreGroup={restoreGroup}
    />
  );
}
