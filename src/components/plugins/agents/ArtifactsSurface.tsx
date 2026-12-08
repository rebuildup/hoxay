/*
 * Artifacts surface (issue #396 read surface, #455 mutations;
 * ADR-0011 boundary): the host's `rebuildup.artifacts` plugin
 * (`herdr-plugins.artifacts/v1` pinned at
 * rebuildup/hoxay-plugins@d23205af, v0.9.0) owns the artifact registry
 * — references to generated files (HTML pages, images, PDFs, generic
 * files) with kind validation, verify, deliver and gc.
 *
 * Reads: `export` (the contract-designated client read surface — the
 * same annotated records as `list` plus `returned`/`complete`/`filters`
 * echo), `search` (free-text over metadata, never payload bytes) and
 * `verify` (read-only integrity re-check). Mutations (issue #455):
 * `register` (existing host paths only — `--stdin` bytes cannot cross
 * `plugin_call`), `delete` (`--force` only after explicit opt-in for
 * referenced records), `deliver` (`--agent` agent.prompt / `--pane`
 * pane.send_text of the resolved path) and `gc` (`--older-than`,
 * dry-run default). Every mutation is gated per host by
 * `artifactsSupportsMutation` (local allowlist ∩ advertised
 * `mutation_commands` ∩ `commands`), confirms through a dialog naming
 * the exact artifact id/path/kind/target, and renders the plugin's
 * result document verbatim — honest `error.kind`/detail on failure,
 * never relabelled.
 *
 * Honesty rules rendered verbatim: `missing_ref`, `owner_stale`,
 * `oversize`, top-level `orphans`/`corrupt`, verify `status`
 * (`ok`|`corrupt`|`missing`) and `issues[]`, gc per-entry
 * `action`/`reason`/`error`. An empty registry is the normal state
 * while no producer registers artifacts — rendered as an honest empty
 * state. Artifact payloads are NEVER rendered inline: `resolved_path`
 * is shown as text (with a copy affordance) because no shell-open
 * bridge exists yet; `kind:"html"` records additionally carry
 * `meta.render {isolation:"required", policy:"client"}` —
 * client-side isolated rendering is a later concern, so HTML is
 * link/copy-only here.
 */
import { useCallback, useEffect, useState, type ReactNode } from "react";
import {
  CopyIcon,
  EraserIcon,
  PackagePlusIcon,
  SearchIcon,
  SendHorizontalIcon,
  ShieldCheckIcon,
  Trash2Icon,
} from "lucide-react";

import { StatusBadge, type StatusBadgeStatus } from "../../ui/feedback/status-badge.tsx";
import { Button } from "../../ui/actions/button.tsx";
import { Input, Textarea } from "../../ui/fields/input.tsx";
import { RefreshIcon } from "../../ui/actions/refresh-icon.tsx";
import { Switch } from "../../ui/actions/switch.tsx";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "../../ui/fields/select.tsx";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogTitle,
} from "../../ui/overlays/dialog.tsx";
import {
  artifactsCapability,
  artifactsErrorHint,
  artifactsSupportsMutation,
  classifyArtifactsError,
  deleteArtifact,
  deliverArtifact,
  fetchArtifactsExport,
  fetchArtifactsSearch,
  fetchArtifactsVerify,
  gcArtifacts,
  refreshArtifacts,
  registerArtifact,
  useArtifactsState,
  type ArtifactRecord,
  type ArtifactVerification,
  type ArtifactsCapability,
  type ArtifactsDeleteResult,
  type ArtifactsDeliverResult,
  type ArtifactsDeliverTargetKind,
  type ArtifactsExportReport,
  type ArtifactsGcReport,
  type ArtifactsMachineStatus,
  type ArtifactsReadOptions,
  type ArtifactsSearchReport,
  type ArtifactsUnavailableReason,
  type ArtifactsVerifyReport,
} from "../../../shell/plugins/activity/artifacts.ts";

const UNAVAILABLE_LABELS: Record<ArtifactsUnavailableReason, string> = {
  not_installed: "artifacts plugin not installed",
  disabled: "artifacts plugin disabled",
  incompatible: "artifacts contract incompatible",
  unreachable: "artifacts host unreachable",
  error: "artifacts unavailable",
};

/** Honest failure text: classified reason + plugin detail verbatim. */
function errorText(error: unknown): string {
  const classified = classifyArtifactsError(error);
  const hint = artifactsErrorHint(error);
  const base = `${classified.reason}${classified.detail ? ` — ${classified.detail}` : ""}`;
  return hint !== null ? `${base} (${hint})` : base;
}

function formatTime(iso: string | null): string {
  if (iso === null) return "—";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleString();
}

function formatBytes(size: number | null): string {
  if (size === null) return "—";
  if (size < 1024) return `${size} B`;
  const units = ["KiB", "MiB", "GiB"];
  let value = size / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value.toFixed(value >= 10 ? 1 : 2)} ${units[unit]}`;
}

/** Basename of the storage ref — the plugin's sanitized filename. */
function artifactFilename(record: ArtifactRecord): string {
  const ref = record.storage.ref;
  if (ref === null || ref === "") return record.artifact_id;
  const name = ref.split("/").pop();
  return name !== undefined && name !== "" ? name : record.artifact_id;
}

const FALLBACK_KINDS = ["html", "image", "pdf", "file", "other"] as const;

/** `owner.created_by` contract values (model.ts CREATED_BY, verbatim). */
const CREATED_BY_VALUES = ["pane", "agent", "handoff", "script", "cli", "unknown"] as const;

function verifyStatus(status: string): StatusBadgeStatus {
  switch (status) {
    case "ok":
      return "ok";
    case "corrupt":
      return "error";
    case "missing":
      return "warning";
    default:
      return "neutral";
  }
}

function gcActionStatus(action: string): StatusBadgeStatus {
  return action === "deleted" || action === "would_delete" ? "warning" : "neutral";
}

/* ------------------------------ artifact row -------------------------- */

function HonestFlags({ record }: { record: ArtifactRecord }) {
  return (
    <>
      {record.missing_ref ? (
        <StatusBadge size="sm" status="error" title="payload missing or unsafe (storage_ref_missing)">
          missing_ref
        </StatusBadge>
      ) : null}
      {record.owner_stale ? (
        <StatusBadge size="sm" status="warning" title="owner pane absent from the live snapshot">
          owner_stale
        </StatusBadge>
      ) : null}
      {record.oversize ? (
        <StatusBadge size="sm" status="warning" title="size exceeds the per-kind cap">
          oversize
        </StatusBadge>
      ) : null}
      {record.warnings
        .filter(
          (w) =>
            w !== "storage_ref_missing" &&
            w !== "owner_stale" &&
            w !== "oversize",
        )
        .map((warning) => (
          <StatusBadge key={warning} size="sm" status="neutral">
            {warning}
          </StatusBadge>
        ))}
    </>
  );
}

export function ArtifactRowView({
  record,
  actions,
}: {
  record: ArtifactRecord;
  /** Mutation action row slot — the container passes
   * `<ArtifactActions …/>`, the fixture passes its own wiring. */
  actions?: ReactNode;
}) {
  const [copied, setCopied] = useState(false);
  const resolvedPath = record.storage.resolved_path;
  const copyPath = () => {
    if (resolvedPath === null) return;
    void navigator.clipboard?.writeText(resolvedPath).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    }).catch(() => {});
  };
  const ownerBits = [
    record.owner.pane_id !== null ? `pane ${record.owner.pane_id}` : null,
    record.owner.agent_session !== null ? `agent ${record.owner.agent_session}` : null,
    record.owner.created_by !== null ? `by ${record.owner.created_by}` : null,
  ].filter((bit): bit is string => bit !== null);
  return (
    <div className="flex min-w-0 flex-col gap-0.5 rounded-md border border-border/60 px-2 py-1.5">
      <div className="flex min-w-0 items-center gap-2">
        <span className="text-2xs text-muted-foreground">{record.kind ?? "unknown"}</span>
        <span className="min-w-0 flex-1 truncate text-xs font-medium">
          {record.title ?? artifactFilename(record)}
        </span>
        <span className="shrink-0 font-mono text-2xs text-muted-foreground/70">
          {record.artifact_id}
        </span>
        <HonestFlags record={record} />
      </div>
      <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-0.5 text-2xs text-muted-foreground">
        <span className="shrink-0">{formatTime(record.created_at)}</span>
        <span className="shrink-0">{formatBytes(record.size)}</span>
        {record.mime !== null ? <span className="shrink-0">{record.mime}</span> : null}
        {record.storage.mode !== null ? (
          <span className="text-2xs text-muted-foreground">{record.storage.mode}</span>
        ) : null}
        {ownerBits.length > 0 ? (
          <span className="min-w-0 truncate">{ownerBits.join(" · ")}</span>
        ) : null}
        {record.session !== null || record.host !== null ? (
          <span className="min-w-0 truncate text-muted-foreground/70">
            {[record.host, record.session].filter((v): v is string => v !== null).join(" / ")}
          </span>
        ) : null}
      </div>
      {resolvedPath !== null ? (
        <div className="flex min-w-0 items-center gap-1.5">
          <span className="min-w-0 flex-1 truncate font-mono text-2xs text-muted-foreground">
            {resolvedPath}
          </span>
          <Button
            size="icon-xs"
            variant="ghost"
            onClick={copyPath}
            aria-label={copied ? "Path copied" : "Copy resolved path"}
            title={copied ? "Copied" : "Copy resolved path"}
          >
            <CopyIcon className="size-3" />
          </Button>
        </div>
      ) : (
        <p className="text-2xs text-muted-foreground/70">no resolved_path reported</p>
      )}
      {record.kind === "html" && record.meta?.render != null ? (
        <p className="text-2xs text-muted-foreground/70">
          html — render isolation required, sandbox/CSP is client-side; open the
          resolved path externally (never rendered inline)
        </p>
      ) : null}
      {record.refs.length > 0 ? (
        <p className="truncate text-2xs text-muted-foreground/70">
          refs: {record.refs.join(", ")}
        </p>
      ) : null}
      {actions}
    </div>
  );
}

/* --------------------------- record mutations -------------------------- */

export type ArtifactRowAction = "deliver" | "delete";

/** Compact target-identity block for the confirmation dialog. */
function artifactIdentityLines(record: ArtifactRecord): string[] {
  const lines: string[] = [
    `artifact ${record.artifact_id}${record.kind !== null ? ` (${record.kind})` : ""}`,
    record.title ?? artifactFilename(record),
    `created ${formatTime(record.created_at)} · ${formatBytes(record.size)}${
      record.mime !== null ? ` · ${record.mime}` : ""
    }`,
  ];
  const hostBits = [record.host, record.session]
    .filter((v): v is string => v !== null)
    .join(" / ");
  if (hostBits !== "") lines.push(`host/session ${hostBits}`);
  if (record.storage.mode !== null) lines.push(`storage ${record.storage.mode}`);
  if (record.storage.resolved_path !== null) {
    lines.push(`path ${record.storage.resolved_path}`);
  }
  if (record.refs.length > 0) {
    lines.push(`refs ${record.refs.join(", ")}`);
  }
  if (record.missing_ref) lines.push("missing_ref — payload absent or unsafe");
  if (record.owner_stale) lines.push("owner_stale — owner pane not in live snapshot");
  return lines;
}

const ROW_ACTION_TITLES: Record<ArtifactRowAction, string> = {
  deliver: "Deliver artifact?",
  delete: "Delete artifact?",
};

const ROW_ACTION_CONFIRM: Record<ArtifactRowAction, string> = {
  deliver: "Deliver",
  delete: "Delete",
};

const ROW_ACTION_DESCRIPTIONS: Record<ArtifactRowAction, string> = {
  deliver:
    "Sends the artifact's resolved path inside agent.prompt (--agent) or pane.send_text (--pane) text — v1 delivery is the path embedded in the message, there is no structured attachment API. --pane delivers literal text: embedded newlines reach the PTY as Enter, so prefer --agent for agent panes. The plugin refuses missing payloads (missing_ref) and stale/absent targets (target_not_found/agent_not_found).",
  delete:
    "Removes the index record permanently; state_copy payloads are deleted too, while path_ref external files are NEVER removed by the plugin. Records carrying refs (handoff/conversations/checkpoint back-references) refuse without --force — tick 'force' only when you accept breaking those references.",
};

export type ArtifactMutationResult =
  | { action: "deliver"; result: ArtifactsDeliverResult }
  | { action: "delete"; result: ArtifactsDeleteResult };

export function ArtifactMutationResultView({ result }: { result: ArtifactMutationResult }) {
  if (result.action === "deliver") {
    const r = result.result;
    return (
      <div className="flex flex-col gap-1 rounded-md border border-border p-2 text-2xs">
        <div className="flex items-center gap-2">
          <StatusBadge size="sm" status="ok">
            delivered
          </StatusBadge>
          <span className="text-muted-foreground">
            {r.method ?? "?"} → {r.target.kind ?? "?"} {r.target.pane_id ?? "?"}
          </span>
        </div>
        <div className="font-mono text-muted-foreground">
          artifact {r.artifact_id ?? "?"}
        </div>
        {r.message !== null ? (
          <pre className="max-h-40 overflow-auto whitespace-pre-wrap rounded-sm bg-muted/40 p-1.5 font-mono text-muted-foreground">
            {r.message}
          </pre>
        ) : null}
      </div>
    );
  }
  const r = result.result;
  return (
    <div className="flex flex-col gap-1 rounded-md border border-border p-2 text-2xs">
      <div className="flex items-center gap-2">
        <StatusBadge size="sm" status="ok">
          deleted
        </StatusBadge>
        <span className="font-mono text-muted-foreground">
          {r.artifact_id ?? "?"}
        </span>
      </div>
      <div className="text-muted-foreground">
        storage {r.storage_mode ?? "?"} · payload{" "}
        {r.removed_payload === true
          ? "removed"
          : r.removed_payload === false
            ? "kept (path_ref external file)"
            : "?"}
      </div>
    </div>
  );
}

/**
 * Confirmation + options dialog for one per-record mutation
 * (`deliver`/`delete`). The identity block always names the exact
 * artifact id/kind/path before anything is sent; `delete` on a
 * referenced record requires the explicit force opt-in. On success the
 * plugin's own result document is rendered verbatim and `onMutated`
 * refetches — the surface never assumes the post-mutation state.
 */
export interface ArtifactMutationDialogViewProps {
  action: ArtifactRowAction;
  record: ArtifactRecord;
  targetKind: ArtifactsDeliverTargetKind;
  paneId: string;
  note: string;
  force: boolean;
  busy: boolean;
  error: string | null;
  result: ArtifactMutationResult | null;
  onTargetKindChange: (value: ArtifactsDeliverTargetKind) => void;
  onPaneIdChange: (value: string) => void;
  onNoteChange: (value: string) => void;
  onForceChange: (checked: boolean) => void;
  onClose: () => void;
  onSubmit: () => void;
}

/**
 * Pure dialog view — all form/result state arrives as props so the
 * fixture can mount any leg (default fields, busy, error, delivered /
 * deleted result) without the `plugin_call` submit path.
 */
export function ArtifactMutationDialogView({
  action,
  record,
  targetKind,
  paneId,
  note,
  force,
  busy,
  error,
  result,
  onTargetKindChange,
  onPaneIdChange,
  onNoteChange,
  onForceChange,
  onClose,
  onSubmit,
}: ArtifactMutationDialogViewProps) {
  const isDeliver = action === "deliver";
  const formValid = !isDeliver || paneId.trim() !== "";
  const referenced = record.refs.length > 0;

  const close = () => {
    if (busy) return;
    onClose();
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
          <DialogTitle>{ROW_ACTION_TITLES[action]}</DialogTitle>
          <DialogDescription>{ROW_ACTION_DESCRIPTIONS[action]}</DialogDescription>
        </DialogHeader>

        <DialogPanel>
          <div className="flex flex-col gap-3">
            <div className="flex flex-col gap-0.5 rounded-md border border-border/60 px-2 py-1.5">
              {artifactIdentityLines(record).map((line) => (
                <p key={line} className="text-2xs text-muted-foreground">
                  {line}
                </p>
              ))}
            </div>

            {isDeliver ? (
              <div className="flex flex-col gap-1.5">
                <div className="flex items-center gap-1.5">
                  <Select
                    value={targetKind}
                    onValueChange={(value) =>
                      onTargetKindChange(value === "pane" ? "pane" : "agent")
                    }
                  >
                    <SelectTrigger aria-label="Deliver target kind" className="w-32">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="agent">agent (agent.prompt)</SelectItem>
                      <SelectItem value="pane">pane (send_text)</SelectItem>
                    </SelectContent>
                  </Select>
                  <Input
                    size="sm"
                    value={paneId}
                    onChange={(e) => onPaneIdChange(e.target.value)}
                    placeholder="target pane id (e.g. w1:p1)"
                    aria-label="Deliver target pane"
                    className="w-44"
                  />
                </div>
                {targetKind === "pane" ? (
                  <p className="text-2xs text-muted-foreground/70">
                    pane target sends literal text via pane.send_text — embedded
                    newlines reach the PTY as Enter
                  </p>
                ) : null}
                <Input
                  size="sm"
                  value={note}
                  onChange={(e) => onNoteChange(e.target.value)}
                  placeholder="note (optional — appended to the delivered message)"
                  aria-label="Deliver note"
                />
              </div>
            ) : (
              <div className="flex flex-col gap-1">
                {referenced ? (
                  <>
                    <p className="text-2xs text-warning">
                      this record carries {record.refs.length} ref
                      {record.refs.length === 1 ? "" : "s"} — delete refuses
                      without --force
                    </p>
                    <div className="flex items-center gap-2 text-2xs text-muted-foreground">
                      <Switch
                        size="sm"
                        checked={force}
                        onCheckedChange={(checked) => onForceChange(checked === true)}
                        aria-label="Force delete referenced artifact"
                      />
                      <span>
                        Force delete (--force) — removes the record despite its
                        back-references; consumers of those refs will dangle
                      </span>
                    </div>
                  </>
                ) : null}
                {record.storage.mode === "path_ref" ? (
                  <p className="text-2xs text-muted-foreground/70">
                    path_ref storage: only the index record is removed — the
                    external file at the resolved path is never touched
                  </p>
                ) : null}
              </div>
            )}

            {error !== null ? (
              <p className="text-2xs text-destructive">mutation failed: {error}</p>
            ) : null}

            {result !== null ? <ArtifactMutationResultView result={result} /> : null}
          </div>
        </DialogPanel>

        <DialogFooter>
          <Button size="sm" variant="ghost" onClick={close} disabled={busy}>
            {result !== null ? "Done" : "Cancel"}
          </Button>
          {result === null ? (
            <Button
              size="sm"
              variant={action === "delete" ? "destructive" : "default"}
              disabled={busy || !formValid}
              onClick={onSubmit}
            >
              {busy ? "Working…" : ROW_ACTION_CONFIRM[action]}
            </Button>
          ) : null}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/**
 * Container half of the per-record mutation dialog — owns the form
 * fields and the `plugin_call` submit; renders the pure view.
 */
function ArtifactMutationDialog({
  machine,
  action,
  record,
  onClose,
  onMutated,
}: {
  machine: string;
  action: ArtifactRowAction;
  record: ArtifactRecord;
  onClose: () => void;
  onMutated: () => void;
}) {
  const isDeliver = action === "deliver";
  const [targetKind, setTargetKind] = useState<ArtifactsDeliverTargetKind>("agent");
  const [paneId, setPaneId] = useState(record.owner.pane_id ?? "");
  const [note, setNote] = useState("");
  const [force, setForce] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<ArtifactMutationResult | null>(null);

  const submit = async () => {
    if (busy || (isDeliver && paneId.trim() === "")) return;
    setBusy(true);
    setError(null);
    try {
      if (isDeliver) {
        const next = await deliverArtifact(machine, {
          artifactId: record.artifact_id,
          targetKind,
          paneId,
          note,
        });
        setResult({ action: "deliver", result: next });
      } else {
        const next = await deleteArtifact(machine, record.artifact_id, force);
        setResult({ action: "delete", result: next });
      }
      // The registry changed plugin-side; refetch rather than assume.
      onMutated();
    } catch (e: unknown) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <ArtifactMutationDialogView
      action={action}
      record={record}
      targetKind={targetKind}
      paneId={paneId}
      note={note}
      force={force}
      busy={busy}
      error={error}
      result={result}
      onTargetKindChange={setTargetKind}
      onPaneIdChange={setPaneId}
      onNoteChange={setNote}
      onForceChange={setForce}
      onClose={onClose}
      onSubmit={() => void submit()}
    />
  );
}

/**
 * Mutation action row for one artifact. Buttons render only when the
 * host capability allows the command; `cap === undefined` (probing) or
 * `null` (unavailable) hides everything.
 */
export interface ArtifactActionsViewProps {
  machine: string;
  record: ArtifactRecord;
  cap: ArtifactsCapability | null | undefined;
  /** Lifted dialog state — `null` = closed. */
  action: ArtifactRowAction | null;
  onActionChange: (action: ArtifactRowAction | null) => void;
  onMutated: () => void;
  /** Dialog slot — the container renders `<ArtifactMutationDialog/>`,
   * the fixture renders `<ArtifactMutationDialogView/>` with fixture
   * state. Only consulted while `action` is set. */
  renderDialog?: (args: {
    action: ArtifactRowAction;
    record: ArtifactRecord;
    onClose: () => void;
    onMutated: () => void;
  }) => ReactNode;
}

/**
 * Pure mutation action row — capability-gated buttons plus the dialog
 * slot. `cap === undefined` (probing) or `null` (unavailable) hides
 * everything.
 */
export function ArtifactActionsView({
  record,
  cap,
  action,
  onActionChange,
  onMutated,
  renderDialog,
}: ArtifactActionsViewProps) {
  const canDeliver = artifactsSupportsMutation(cap, "deliver") === true;
  const canDelete = artifactsSupportsMutation(cap, "delete") === true;

  if (!canDeliver && !canDelete) return null;

  return (
    <div className="flex flex-col gap-1">
      <div className="flex flex-wrap items-center gap-1">
        {canDeliver ? (
          <Button
            size="xs"
            variant="ghost-muted"
            onClick={() => onActionChange("deliver")}
          >
            <SendHorizontalIcon />
            Deliver…
          </Button>
        ) : null}
        {canDelete ? (
          <Button
            size="xs"
            variant="ghost-destructive"
            onClick={() => onActionChange("delete")}
          >
            <Trash2Icon />
            Delete
          </Button>
        ) : null}
      </div>
      {action !== null && renderDialog !== undefined
        ? renderDialog({ action, record, onClose: () => onActionChange(null), onMutated })
        : null}
    </div>
  );
}

type ArtifactActionsProps = Omit<
  ArtifactActionsViewProps,
  "action" | "onActionChange" | "renderDialog"
>;

/** Container half — owns the per-row dialog open state and mounts the
 * real submit dialog. */
function ArtifactActions(props: ArtifactActionsProps) {
  const [action, setAction] = useState<ArtifactRowAction | null>(null);
  return (
    <ArtifactActionsView
      {...props}
      action={action}
      onActionChange={setAction}
      renderDialog={({ action: a, record, onClose, onMutated }) => (
        <ArtifactMutationDialog
          machine={props.machine}
          action={a}
          record={record}
          onClose={onClose}
          onMutated={onMutated}
        />
      )}
    />
  );
}

/* ------------------------- surface mutations --------------------------- */

/**
 * `register` dialog — registers an existing host path. `--stdin` is
 * never offered (payload bytes cannot cross `plugin_call`); kind,
 * storage, created-by and refs are optional and left unset they are
 * inferred/defaulted plugin-side, never fabricated here. Refs are one
 * per line (`<plugin>:<kind>/<id>` convention).
 */
export interface RegisterArtifactDialogViewProps {
  kinds: readonly string[];
  path: string;
  kind: string;
  storage: string;
  title: string;
  paneId: string;
  createdBy: string;
  refs: string;
  busy: boolean;
  error: string | null;
  record: ArtifactRecord | null;
  onPathChange: (value: string) => void;
  onKindChange: (value: string) => void;
  onStorageChange: (value: string) => void;
  onTitleChange: (value: string) => void;
  onPaneIdChange: (value: string) => void;
  onCreatedByChange: (value: string) => void;
  onRefsChange: (value: string) => void;
  onClose: () => void;
  onSubmit: () => void;
}

/** Pure register dialog view — form/result state arrives as props. */
export function RegisterArtifactDialogView({
  kinds,
  path,
  kind,
  storage,
  title,
  paneId,
  createdBy,
  refs,
  busy,
  error,
  record,
  onPathChange,
  onKindChange,
  onStorageChange,
  onTitleChange,
  onPaneIdChange,
  onCreatedByChange,
  onRefsChange,
  onClose,
  onSubmit,
}: RegisterArtifactDialogViewProps) {
  const formValid = path.trim() !== "";

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !busy) onClose();
      }}
    >
      <DialogContent className="max-w-lg">
        <DialogHeader>
          <DialogTitle>Register artifact?</DialogTitle>
          <DialogDescription>
            Registers an existing file on this host into the artifact
            registry. state_copy (default) copies the payload into plugin
            state; path_ref stores only the resolved path. HTML payloads
            must open like a document — the plugin validates shape, never
            renders.
          </DialogDescription>
        </DialogHeader>

        <DialogPanel>
          <div className="flex flex-col gap-3">
            <div className="grid grid-cols-[5rem_1fr] items-center gap-1.5">
              <span className="text-2xs text-muted-foreground">path</span>
              <Input
                size="sm"
                value={path}
                onChange={(e) => onPathChange(e.target.value)}
                placeholder="/absolute/path/to/file"
                aria-label="Artifact source path"
              />
              <span className="text-2xs text-muted-foreground">kind</span>
              <Select
                value={kind === "" ? "__auto__" : kind}
                onValueChange={(value) => onKindChange(value === "__auto__" ? "" : value)}
              >
                <SelectTrigger aria-label="Artifact kind" className="w-full">
                  <SelectValue>
                    {(value) => (value === "__auto__" ? "auto (infer)" : value)}
                  </SelectValue>
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="__auto__">auto (infer from extension/MIME)</SelectItem>
                  {kinds.map((k) => (
                    <SelectItem key={k} value={k}>
                      {k}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <span className="text-2xs text-muted-foreground">storage</span>
              <Select
                value={storage === "" ? "__default__" : storage}
                onValueChange={(value) =>
                  onStorageChange(value === "__default__" ? "" : value)
                }
              >
                <SelectTrigger aria-label="Storage mode" className="w-full">
                  <SelectValue>
                    {(value) =>
                      value === "__default__" ? "default (state_copy)" : value
                    }
                  </SelectValue>
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="__default__">default (state_copy)</SelectItem>
                  <SelectItem value="state_copy">state_copy</SelectItem>
                  <SelectItem value="path_ref">path_ref</SelectItem>
                </SelectContent>
              </Select>
              <span className="text-2xs text-muted-foreground">title</span>
              <Input
                size="sm"
                value={title}
                onChange={(e) => onTitleChange(e.target.value)}
                placeholder="optional display name"
                aria-label="Artifact title"
              />
              <span className="text-2xs text-muted-foreground">pane</span>
              <Input
                size="sm"
                value={paneId}
                onChange={(e) => onPaneIdChange(e.target.value)}
                placeholder="owner pane id (e.g. w1:p1)"
                aria-label="Owner pane"
              />
              <span className="text-2xs text-muted-foreground">created by</span>
              <Select
                value={createdBy === "" ? "__any__" : createdBy}
                onValueChange={(value) =>
                  onCreatedByChange(value === "__any__" ? "" : value)
                }
              >
                <SelectTrigger aria-label="Created by" className="w-full">
                  <SelectValue>
                    {(value) => (value === "__any__" ? "plugin default" : value)}
                  </SelectValue>
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="__any__">plugin default</SelectItem>
                  {CREATED_BY_VALUES.map((value) => (
                    <SelectItem key={value} value={value}>
                      {value}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
            <div className="flex flex-col gap-1">
              <span className="text-2xs text-muted-foreground">
                refs (optional — one per line, e.g.{" "}
                <span className="font-mono">conversations:event/evt-1</span>;
                referenced records refuse delete/gc without force)
              </span>
              <Textarea
                value={refs}
                onChange={(e) => onRefsChange(e.target.value)}
                placeholder={"conversations:event/evt-1\nhandoff:record/h-1"}
                aria-label="Artifact refs"
                className="min-h-14"
              />
            </div>

            {path.trim() !== "" ? (
              <p className="text-2xs text-muted-foreground">
                registers <span className="font-mono">{path.trim()}</span>
                {kind !== "" ? ` as ${kind}` : ""}
                {storage !== "" ? ` (${storage})` : ""}
              </p>
            ) : null}
            {error !== null ? (
              <p className="text-2xs text-destructive">register failed: {error}</p>
            ) : null}
            {record !== null ? (
              <div className="flex flex-col gap-1 rounded-md border border-border p-2 text-2xs">
                <div className="flex items-center gap-2">
                  <span className="text-2xs text-muted-foreground">{record.kind ?? "unknown"}</span>
                  <span className="font-mono text-muted-foreground">
                    {record.artifact_id}
                  </span>
                </div>
                <div className="text-muted-foreground">
                  {record.title ?? artifactFilename(record)}
                  {record.storage.resolved_path !== null
                    ? ` · ${record.storage.resolved_path}`
                    : ""}
                </div>
                {record.warnings.length > 0 ? (
                  <div className="text-muted-foreground">
                    warnings: {record.warnings.join(", ")}
                  </div>
                ) : null}
              </div>
            ) : null}
          </div>
        </DialogPanel>

        <DialogFooter>
          <Button size="sm" variant="ghost" onClick={onClose} disabled={busy}>
            {record !== null ? "Done" : "Cancel"}
          </Button>
          {record === null ? (
            <Button
              size="sm"
              disabled={busy || !formValid}
              onClick={onSubmit}
            >
              {busy ? "Working…" : "Register"}
            </Button>
          ) : null}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Container half of the register dialog — owns form fields and the
 * `plugin_call` submit; renders the pure view. */
function RegisterArtifactDialog({
  machine,
  kinds,
  onClose,
  onMutated,
}: {
  machine: string;
  kinds: readonly string[];
  onClose: () => void;
  onMutated: () => void;
}) {
  const [path, setPath] = useState("");
  const [kind, setKind] = useState("");
  const [storage, setStorage] = useState("");
  const [title, setTitle] = useState("");
  const [paneId, setPaneId] = useState("");
  const [createdBy, setCreatedBy] = useState("");
  const [refs, setRefs] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [record, setRecord] = useState<ArtifactRecord | null>(null);

  const submit = async () => {
    if (busy || path.trim() === "") return;
    setBusy(true);
    setError(null);
    try {
      const next = await registerArtifact(machine, {
        path,
        ...(kind !== "" ? { kind } : {}),
        ...(storage !== "" ? { storage } : {}),
        ...(title.trim() !== "" ? { title } : {}),
        ...(paneId.trim() !== "" ? { paneId } : {}),
        ...(createdBy !== "" ? { createdBy } : {}),
        refs: refs
          .split("\n")
          .map((line) => line.trim())
          .filter((line) => line !== ""),
      });
      setRecord(next);
      onMutated();
    } catch (e: unknown) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <RegisterArtifactDialogView
      kinds={kinds}
      path={path}
      kind={kind}
      storage={storage}
      title={title}
      paneId={paneId}
      createdBy={createdBy}
      refs={refs}
      busy={busy}
      error={error}
      record={record}
      onPathChange={setPath}
      onKindChange={setKind}
      onStorageChange={setStorage}
      onTitleChange={setTitle}
      onPaneIdChange={setPaneId}
      onCreatedByChange={setCreatedBy}
      onRefsChange={setRefs}
      onClose={onClose}
      onSubmit={() => void submit()}
    />
  );
}

/**
 * `gc` dialog — age-based retention. `--dry-run` is the default and
 * performs the full evaluation with zero mutation; unchecking it sends
 * the real collect. The plugin's per-entry report (`deleted` /
 * `would_delete` / `skipped` + verbatim `reason`/`error`) and totals
 * are rendered verbatim — referenced records are skipped, never
 * collected, and `path_ref` external files are never deleted.
 */
export interface GcArtifactsDialogViewProps {
  olderThan: string;
  dryRun: boolean;
  busy: boolean;
  error: string | null;
  report: ArtifactsGcReport | null;
  onOlderThanChange: (value: string) => void;
  onDryRunChange: (checked: boolean) => void;
  onClose: () => void;
  onSubmit: () => void;
}

/** Pure gc dialog view — form/report state arrives as props. */
export function GcArtifactsDialogView({
  olderThan,
  dryRun,
  busy,
  error,
  report,
  onOlderThanChange,
  onDryRunChange,
  onClose,
  onSubmit,
}: GcArtifactsDialogViewProps) {
  const olderThanDate = olderThan === "" ? null : new Date(olderThan);
  const olderThanValid =
    olderThanDate !== null && !Number.isNaN(olderThanDate.getTime());
  const formValid = olderThanValid;

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !busy) onClose();
      }}
    >
      <DialogContent className="max-w-lg">
        <DialogHeader>
          <DialogTitle>Collect old artifacts?</DialogTitle>
          <DialogDescription>
            Removes unreferenced artifact records created strictly before
            the cutoff. state_copy payloads are deleted with the record;
            path_ref external files are never touched. Referenced records
            are always skipped. Dry run previews the full evaluation with
            zero mutation.
          </DialogDescription>
        </DialogHeader>

        <DialogPanel>
          <div className="flex flex-col gap-3">
            <div className="flex flex-wrap items-center gap-2">
              <Input
                size="sm"
                type="datetime-local"
                value={olderThan}
                onChange={(e) => onOlderThanChange(e.target.value)}
                aria-label="Collect artifacts older than"
                title="Collect artifacts older than (created_at strictly before)"
              />
              <div className="flex items-center gap-2 text-2xs text-muted-foreground">
                <Switch
                  size="sm"
                  checked={dryRun}
                  onCheckedChange={(checked) => onDryRunChange(checked === true)}
                  aria-label="Dry run"
                />
                <span>dry run (evaluate only, no mutation)</span>
              </div>
            </div>
            {olderThan !== "" && !olderThanValid ? (
              <p className="text-2xs text-destructive">enter a valid date/time</p>
            ) : null}
            {error !== null ? (
              <p className="text-2xs text-destructive">gc failed: {error}</p>
            ) : null}

            {report !== null ? (
              <div className="flex flex-col gap-1.5 rounded-md border border-border p-2 text-2xs">
                <div className="flex flex-wrap items-center gap-2">
                  <StatusBadge size="sm" status={report.dryRun === true ? "info" : "ok"}>
                    {report.dryRun === true ? "dry run" : "collected"}
                  </StatusBadge>
                  <span className="text-muted-foreground">
                    older than {report.olderThan ?? "?"} · evaluated{" "}
                    {report.evaluated ?? "?"} · expired {report.expired ?? "?"}
                  </span>
                </div>
                <div className="text-muted-foreground">
                  {report.totals.deleted ?? "?"} deleted ·{" "}
                  {report.totals.would_delete ?? "?"} would delete ·{" "}
                  {report.totals.skipped_referenced ?? "?"} skipped (referenced)
                  · {report.totals.skipped_other ?? "?"} skipped (other) ·{" "}
                  {report.totals.kept ?? "?"} kept
                  {(report.totals.errors ?? 0) > 0
                    ? ` · ${report.totals.errors} error${report.totals.errors === 1 ? "" : "s"}`
                    : ""}
                </div>
                {report.entries.length > 0 ? (
                  <div className="flex max-h-48 flex-col gap-0.5 overflow-auto">
                    {report.entries.map((entry) => (
                      <div
                        key={entry.artifact_id}
                        className="flex min-w-0 items-center gap-2 rounded-sm px-1 py-0.5"
                      >
                        <StatusBadge
                          size="sm"
                          status={gcActionStatus(entry.action ?? "")}
                        >
                          {entry.action ?? "?"}
                        </StatusBadge>
                        <span className="min-w-0 flex-1 truncate font-mono">
                          {entry.artifact_id}
                        </span>
                        <span className="shrink-0 text-muted-foreground/70">
                          {entry.reason ?? entry.storage_mode ?? ""}
                          {entry.removed_payload === true ? " · payload removed" : ""}
                          {entry.error !== null ? ` · ${entry.error}` : ""}
                        </span>
                      </div>
                    ))}
                  </div>
                ) : (
                  <p className="text-muted-foreground">no entries reported</p>
                )}
                {report.orphans.length > 0 || report.corrupt.length > 0 ? (
                  <div className="text-muted-foreground/70">
                    {report.orphans.length > 0
                      ? `${report.orphans.length} orphan payload dir(s): ${report.orphans.join(", ")}`
                      : ""}
                    {report.orphans.length > 0 && report.corrupt.length > 0 ? " · " : ""}
                    {report.corrupt.length > 0
                      ? `${report.corrupt.length} corrupt index record(s): ${report.corrupt.join(", ")}`
                      : ""}
                  </div>
                ) : null}
              </div>
            ) : null}
          </div>
        </DialogPanel>

        <DialogFooter>
          <Button size="sm" variant="ghost" onClick={onClose} disabled={busy}>
            {report !== null ? "Done" : "Cancel"}
          </Button>
          {report === null ? (
            <Button
              size="sm"
              variant={dryRun ? "default" : "destructive"}
              disabled={busy || !formValid}
              onClick={onSubmit}
            >
              {busy ? "Working…" : dryRun ? "Preview" : "Collect"}
            </Button>
          ) : null}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Container half of the gc dialog — owns form fields and the
 * `plugin_call` submit; renders the pure view. */
function GcArtifactsDialog({
  machine,
  onClose,
  onMutated,
}: {
  machine: string;
  onClose: () => void;
  onMutated: () => void;
}) {
  const [olderThan, setOlderThan] = useState("");
  const [dryRun, setDryRun] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [report, setReport] = useState<ArtifactsGcReport | null>(null);

  const submit = async () => {
    const olderThanDate = olderThan === "" ? null : new Date(olderThan);
    if (busy || olderThanDate === null || Number.isNaN(olderThanDate.getTime())) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const next = await gcArtifacts(machine, {
        olderThan: olderThanDate.toISOString(),
        dryRun,
      });
      setReport(next);
      onMutated();
    } catch (e: unknown) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <GcArtifactsDialogView
      olderThan={olderThan}
      dryRun={dryRun}
      busy={busy}
      error={error}
      report={report}
      onOlderThanChange={setOlderThan}
      onDryRunChange={setDryRun}
      onClose={onClose}
      onSubmit={() => void submit()}
    />
  );
}

/* --------------------------- honesty footer --------------------------- */

export function HonestyFooter({ report }: { report: ArtifactsExportReport | ArtifactsSearchReport | ArtifactsVerifyReport }) {
  return (
    <div className="flex flex-col gap-0.5">
      {"complete" in report && report.complete === false ? (
        <p className="text-2xs text-warning">
          export truncated — showing {report.returned ?? "?"} of{" "}
          {report.total ?? "?"} artifacts
        </p>
      ) : null}
      {report.orphans.length > 0 ? (
        <p className="text-2xs text-muted-foreground">
          {report.orphans.length} orphan payload dir
          {report.orphans.length === 1 ? "" : "s"} (no index record):{" "}
          <span className="font-mono">{report.orphans.join(", ")}</span>
        </p>
      ) : null}
      {report.corrupt.length > 0 ? (
        <p className="text-2xs text-muted-foreground">
          {report.corrupt.length} corrupt index record
          {report.corrupt.length === 1 ? "" : "s"} (failed parsing):{" "}
          <span className="font-mono">{report.corrupt.join(", ")}</span>
        </p>
      ) : null}
    </div>
  );
}

/* ------------------------------ filter bar ---------------------------- */

export interface ArtifactFilters {
  kind: string;
  paneId: string;
  createdBy: string;
}

const EMPTY_FILTERS: ArtifactFilters = { kind: "", paneId: "", createdBy: "" };

function filtersToOptions(filters: ArtifactFilters): ArtifactsReadOptions {
  return {
    ...(filters.kind !== "" ? { kind: filters.kind } : {}),
    ...(filters.paneId.trim() !== "" ? { paneId: filters.paneId.trim() } : {}),
    ...(filters.createdBy !== "" ? { createdBy: filters.createdBy } : {}),
  };
}

export function FilterBar({
  filters,
  kinds,
  onChange,
}: {
  filters: ArtifactFilters;
  kinds: readonly string[];
  onChange: (next: ArtifactFilters) => void;
}) {
  return (
    <div className="flex flex-wrap items-center gap-x-2 gap-y-1.5">
      {/* Visible field labels: the selects' "__all__" sentinel values
          read as unlabeled duplicate dropdowns without them, and the
          pane input's placeholder clipped at narrow widths (issue
          #480). SelectValue gets an explicit mapper so the trigger
          never falls back to the raw sentinel when items are
          unmounted. */}
      <span className="flex items-center gap-1 text-2xs text-muted-foreground/70">
        kind
        <Select
          value={filters.kind === "" ? "__all__" : filters.kind}
          onValueChange={(value) =>
            onChange({ ...filters, kind: value === "__all__" ? "" : value })
          }
        >
          <SelectTrigger aria-label="Kind filter" className="w-28">
            <SelectValue>
              {(value) => (value === "__all__" ? "all kinds" : value)}
            </SelectValue>
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="__all__">all kinds</SelectItem>
            {kinds.map((kind) => (
              <SelectItem key={kind} value={kind}>
                {kind}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </span>
      <span className="flex items-center gap-1 text-2xs text-muted-foreground/70">
        pane
        <Input
          size="sm"
          value={filters.paneId}
          onChange={(e) => onChange({ ...filters, paneId: e.target.value })}
          placeholder="e.g. w1:p1"
          aria-label="Pane filter"
          className="w-28"
        />
      </span>
      <span className="flex items-center gap-1 text-2xs text-muted-foreground/70">
        creator
        <Select
          value={filters.createdBy === "" ? "__all__" : filters.createdBy}
          onValueChange={(value) =>
            onChange({ ...filters, createdBy: value === "__all__" ? "" : value })
          }
        >
          <SelectTrigger aria-label="Created-by filter" className="w-32">
            <SelectValue>
              {(value) => (value === "__all__" ? "any creator" : value)}
            </SelectValue>
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="__all__">any creator</SelectItem>
            {CREATED_BY_VALUES.map((value) => (
              <SelectItem key={value} value={value}>
                {value}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </span>
    </div>
  );
}

/** Debounced filter options so typing does not spam plugin calls. */
function useDebouncedOptions(filters: ArtifactFilters): ArtifactsReadOptions {
  const [options, setOptions] = useState<ArtifactsReadOptions>(() =>
    filtersToOptions(filters),
  );
  useEffect(() => {
    const timer = setTimeout(() => setOptions(filtersToOptions(filters)), 400);
    return () => clearTimeout(timer);
  }, [filters]);
  return options;
}

const filtersActive = (filters: ArtifactFilters) =>
  filters.kind !== "" || filters.paneId.trim() !== "" || filters.createdBy !== "";

/* ---------------------------- registry section ------------------------ */

export interface RegistryViewProps {
  /** Any registry filter active → "(filtered)" heading suffix. */
  active: boolean;
  loading: boolean;
  error: string | null;
  report: ArtifactsExportReport | null;
  canRegister: boolean;
  onRegister: () => void;
  /** Row action slot — container passes `<ArtifactActions/>`, the
   * fixture passes its own dialog wiring. */
  renderRowActions?: ((record: ArtifactRecord) => ReactNode) | undefined;
}

/** Pure registry section — report/loading/error arrive as props. */
export function RegistryView({
  active,
  loading,
  error,
  report,
  canRegister,
  onRegister,
  renderRowActions,
}: RegistryViewProps) {
  return (
    <section className="flex flex-col gap-1.5">
      <h3 className="text-2xs font-medium uppercase tracking-wide text-muted-foreground">
        Registry{active ? " (filtered)" : ""}
      </h3>
      {loading && report === null ? (
        <p className="text-2xs text-muted-foreground">loading artifacts…</p>
      ) : null}
      {error !== null ? (
        <p className="text-2xs text-destructive">export failed: {error}</p>
      ) : null}
      {report !== null ? (
        <>
          {report.artifacts.length === 0 ? (
            <div className="flex flex-col items-start gap-1.5">
              <p className="text-2xs text-muted-foreground">
                {active
                  ? "no artifacts match these filters"
                  : "no artifacts registered — producer plugins may not exist yet; an empty registry is honest, not an error"}
              </p>
              {!active && canRegister ? (
                <Button size="sm" onClick={onRegister}>
                  <PackagePlusIcon />
                  Register artifact…
                </Button>
              ) : null}
            </div>
          ) : (
            <div className="flex flex-col gap-1">
              {report.artifacts.map((record) => (
                <ArtifactRowView
                  key={record.artifact_id}
                  record={record}
                  actions={renderRowActions?.(record)}
                />
              ))}
            </div>
          )}
          {report.total !== null ? (
            <p className="text-2xs text-muted-foreground/70">
              {report.artifacts.length} of {report.total} artifact
              {report.total === 1 ? "" : "s"}
              {report.session !== null ? ` · session ${report.session}` : ""}
            </p>
          ) : null}
          <HonestyFooter report={report} />
        </>
      ) : null}
    </section>
  );
}

/* ------------------------------- search -------------------------------- */

export interface SearchFilters extends ArtifactFilters {
  since: string;
  until: string;
}

export interface SearchViewProps {
  filters: SearchFilters;
  onFiltersChange: (next: SearchFilters) => void;
  query: string;
  onQueryChange: (value: string) => void;
  loading: boolean;
  error: string | null;
  /** The submitted query echo — results render only once a search ran. */
  searched: string | null;
  report: ArtifactsSearchReport | null;
  onSubmit: () => void;
  renderRowActions?: ((record: ArtifactRecord) => ReactNode) | undefined;
}

/** Pure search section — form/result state arrives as props. */
export function SearchView({
  filters,
  onFiltersChange,
  query,
  onQueryChange,
  loading,
  error,
  searched,
  report,
  onSubmit,
  renderRowActions,
}: SearchViewProps) {
  return (
    <section className="flex flex-col gap-1.5">
      <h3 className="text-2xs font-medium uppercase tracking-wide text-muted-foreground">
        Search
      </h3>
      <form
        className="flex flex-wrap items-center gap-1.5"
        onSubmit={(e) => {
          e.preventDefault();
          onSubmit();
        }}
      >
        <Input
          size="sm"
          type="search"
          value={query}
          onChange={(e) => onQueryChange(e.target.value)}
          placeholder="Search artifact metadata…"
          aria-label="Search artifacts"
          className="min-w-40 flex-1"
        />
        {/* Visible from/to labels: two identical datetime fields read
            as a duplicate pair without them (same fix as the Usage
            surface, issue #417; flagged again in #480). */}
        <span className="flex items-center gap-1 text-2xs text-muted-foreground/70">
          from
          <Input
            size="sm"
            type="datetime-local"
            value={filters.since}
            onChange={(e) => onFiltersChange({ ...filters, since: e.target.value })}
            aria-label="Since"
            title="Since (inclusive, created_at)"
          />
        </span>
        <span className="flex items-center gap-1 text-2xs text-muted-foreground/70">
          to
          <Input
            size="sm"
            type="datetime-local"
            value={filters.until}
            onChange={(e) => onFiltersChange({ ...filters, until: e.target.value })}
            aria-label="Until"
            title="Until (inclusive, created_at)"
          />
        </span>
        <Button
          size="sm"
          type="submit"
          variant={loading || query.trim() === "" ? "secondary" : "default"}
          disabled={loading || query.trim() === ""}
        >
          <SearchIcon />
          {loading ? "Searching…" : "Search"}
        </Button>
      </form>
      {error !== null ? (
        <p className="text-2xs text-destructive">search failed: {error}</p>
      ) : null}
      {searched !== null && report !== null ? (
        <div className="flex flex-col gap-1">
          {report.artifacts.length === 0 ? (
            <p className="text-2xs text-muted-foreground">
              no artifacts match &quot;{searched}&quot;
            </p>
          ) : (
            <>
              <p className="text-2xs text-muted-foreground/70">
                {report.artifacts.length} of {report.total ?? report.artifacts.length} match
                {report.total !== null && report.artifacts.length < report.total
                  ? " (truncated by limit)"
                  : ""}
              </p>
              {report.artifacts.map((record) => (
                <ArtifactRowView
                  key={record.artifact_id}
                  record={record}
                  actions={renderRowActions?.(record)}
                />
              ))}
            </>
          )}
          <HonestyFooter report={report} />
        </div>
      ) : null}
    </section>
  );
}

/* ------------------------------- verify -------------------------------- */

export interface VerifyViewProps {
  loading: boolean;
  error: string | null;
  report: ArtifactsVerifyReport | null;
  onVerify: () => void;
}

/** Pure verify section — report/loading/error arrive as props. */
export function VerifyView({ loading, error, report, onVerify }: VerifyViewProps) {
  return (
    <section className="flex flex-col gap-1.5">
      <div className="flex items-center justify-between gap-2">
        <h3 className="text-2xs font-medium uppercase tracking-wide text-muted-foreground">
          Integrity verify
        </h3>
        <Button
          size="xs"
          variant="ghost"
          onClick={onVerify}
          disabled={loading}
          title="Re-check payload existence, sha256, size, mime and oversize flags (read-only; may hash every payload)"
        >
          <ShieldCheckIcon className={loading ? "animate-pulse" : undefined} />
          {loading ? "Verifying…" : "Verify"}
        </Button>
      </div>
      <p className="text-2xs text-muted-foreground/70">
        read-only health report — ok | corrupt | missing per artifact
      </p>
      {error !== null ? (
        <p className="text-2xs text-destructive">verify failed: {error}</p>
      ) : null}
      {report !== null ? (
        <div className="flex flex-col gap-1">
          <p className="flex flex-wrap items-center gap-2 text-2xs text-muted-foreground">
            <span>
              {report.summary.total ?? report.results.length} checked —{" "}
              <span className="font-medium text-success-foreground">
                {report.summary.ok ?? "?"} ok
              </span>
              ,{" "}
              <span className="font-medium text-destructive-foreground">
                {report.summary.corrupt ?? "?"} corrupt
              </span>
              ,{" "}
              <span className="font-medium text-warning-foreground">
                {report.summary.missing ?? "?"} missing
              </span>
            </span>
          </p>
          {report.results.length === 0 ? (
            <p className="text-2xs text-muted-foreground">no artifacts to verify</p>
          ) : (
            report.results.map((result) => (
              <VerifyRow key={result.artifact_id} result={result} />
            ))
          )}
          <HonestyFooter report={report} />
        </div>
      ) : null}
    </section>
  );
}

function VerifyRow({ result }: { result: ArtifactVerification }) {
  const record = result.artifact;
  const failedChecks = (
    [
      ["payload_exists", result.checks.payload_exists],
      ["sha256_match", result.checks.sha256_match],
      ["size_match", result.checks.size_match],
      ["mime_match", result.checks.mime_match],
    ] as const
  ).filter(([, value]) => value === false);
  return (
    <div className="flex min-w-0 flex-col gap-0.5 rounded-md border border-border/60 px-2 py-1.5">
      <div className="flex min-w-0 items-center gap-2">
        <StatusBadge size="sm" status={verifyStatus(result.status)}>
          {result.status}
        </StatusBadge>
        <span className="min-w-0 flex-1 truncate font-mono text-2xs">
          {result.artifact_id}
        </span>
        {record?.kind != null ? (
          <span className="text-2xs text-muted-foreground">{record.kind}</span>
        ) : null}
      </div>
      {result.issues.length > 0 ? (
        <p className="text-2xs text-muted-foreground">
          issues: {result.issues.join(", ")}
        </p>
      ) : null}
      {failedChecks.length > 0 ? (
        <p className="text-2xs text-muted-foreground/70">
          failed checks: {failedChecks.map(([name]) => name).join(", ")}
        </p>
      ) : null}
      {record !== null && record.title !== null ? (
        <p className="truncate text-2xs text-muted-foreground/70">{record.title}</p>
      ) : null}
    </div>
  );
}

/* -------------------------------- surface ------------------------------ */

export interface ArtifactsRegistrySlot {
  active: boolean;
  loading: boolean;
  error: string | null;
  report: ArtifactsExportReport | null;
}

export interface ArtifactsSearchSlot {
  query: string;
  loading: boolean;
  error: string | null;
  searched: string | null;
  report: ArtifactsSearchReport | null;
}

export interface ArtifactsVerifySlot {
  loading: boolean;
  error: string | null;
  report: ArtifactsVerifyReport | null;
}

export interface ArtifactsSurfaceViewProps {
  status: ArtifactsMachineStatus;
  /** Latest `export` report kept by the store — gates the sections and
   * feeds the "(showing last known registry)" suffix. */
  report: ArtifactsExportReport | null;
  reportError: string | null;
  refreshing: boolean;
  filters: ArtifactFilters;
  searchFilters: SearchFilters;
  kinds: readonly string[];
  canRegister: boolean;
  canGc: boolean;
  registry: ArtifactsRegistrySlot;
  search: ArtifactsSearchSlot;
  verify: ArtifactsVerifySlot;
  onFiltersChange: (next: ArtifactFilters) => void;
  onSearchFiltersChange: (next: SearchFilters) => void;
  onSearchQueryChange: (value: string) => void;
  onSearchSubmit: () => void;
  onVerify: () => void;
  onRefresh: () => void;
  onRegister: () => void;
  onGc: () => void;
  /** Row action wiring — container passes `<ArtifactActions/>`, the
   * fixture passes `ArtifactActionsView` + fixture dialog state. */
  renderRowActions?: ((record: ArtifactRecord) => ReactNode) | undefined;
  registerDialog?: ReactNode;
  gcDialog?: ReactNode;
}

/** Pure surface view — every fetch/dialog state arrives as props. */
export function ArtifactsSurfaceView({
  status,
  report,
  reportError,
  refreshing,
  filters,
  searchFilters,
  kinds,
  canRegister,
  canGc,
  registry,
  search,
  verify,
  onFiltersChange,
  onSearchFiltersChange,
  onSearchQueryChange,
  onSearchSubmit,
  onVerify,
  onRefresh,
  onRegister,
  onGc,
  renderRowActions,
  registerDialog,
  gcDialog,
}: ArtifactsSurfaceViewProps) {
  const sectionsVisible = status.kind === "ready" || report !== null;
  return (
    <div className="flex h-full min-h-0 flex-col">
      <DialogPanel scrollAreaClassName="min-h-0 flex-1">
        {/* flex-wrap + ml-auto: in a narrow docked panel/sheet the
            action row drops below the intro instead of clipping the
            Refresh button past the right edge (issue #480). */}
        <div className="flex flex-wrap items-start gap-2">
          <p className="min-w-0 flex-1 basis-56 text-2xs text-muted-foreground">
            Artifact registry from the rebuildup.artifacts plugin —
            references to generated files (html/image/pdf/file/other)
            with kind validation and integrity checks. Reads:
            export/search/verify; mutations (register/delete/deliver/gc)
            are offered per host capability behind confirmation dialogs.
            Payloads are never rendered inline — resolved_path is shown
            for external open.
          </p>
          <div className="ml-auto flex shrink-0 items-center gap-1">
            {canRegister ? (
              <Button
                size="xs"
                variant="ghost"
                onClick={onRegister}
                title="Register an existing host file into the artifact registry"
              >
                <PackagePlusIcon />
                Register…
              </Button>
            ) : null}
            {canGc ? (
              <Button
                size="xs"
                variant="ghost"
                onClick={onGc}
                title="Collect unreferenced artifacts older than a cutoff (dry-run first)"
              >
                <EraserIcon />
                GC…
              </Button>
            ) : null}
            <Button
              size="xs"
              variant="ghost"
              onClick={onRefresh}
              disabled={refreshing}
              aria-label="Refresh artifacts"
            >
              <RefreshIcon refreshing={refreshing} />
              Refresh
            </Button>
          </div>
        </div>

        {status.kind === "loading" ? (
          <p className="py-4 text-center text-xs text-muted-foreground">
            loading artifacts…
          </p>
        ) : status.kind === "unavailable" ? (
          <p className="py-4 text-center text-xs text-muted-foreground">
            {UNAVAILABLE_LABELS[status.reason]}
            {status.detail ? ` — ${status.detail}` : ""}
            {report !== null ? " (showing last known registry)" : ""}
          </p>
        ) : null}

        {reportError !== null ? (
          <p className="text-2xs text-destructive">export failed: {reportError}</p>
        ) : null}

        {sectionsVisible ? (
          <div className="flex flex-col gap-4">
            <div className="flex flex-col gap-1.5">
              <FilterBar filters={filters} kinds={kinds} onChange={onFiltersChange} />
            </div>
            <RegistryView
              active={registry.active}
              loading={registry.loading}
              error={registry.error}
              report={registry.report}
              canRegister={canRegister}
              onRegister={onRegister}
              renderRowActions={renderRowActions}
            />
            <SearchView
              filters={searchFilters}
              onFiltersChange={onSearchFiltersChange}
              query={search.query}
              onQueryChange={onSearchQueryChange}
              loading={search.loading}
              error={search.error}
              searched={search.searched}
              report={search.report}
              onSubmit={onSearchSubmit}
              renderRowActions={renderRowActions}
            />
            <VerifyView
              loading={verify.loading}
              error={verify.error}
              report={verify.report}
              onVerify={onVerify}
            />
          </div>
        ) : null}
      </DialogPanel>

      {registerDialog}
      {gcDialog}
    </div>
  );
}

export function ArtifactsSurface({ machine }: { machine: string }) {
  const state = useArtifactsState(machine);
  const [cap, setCap] = useState<ArtifactsCapability | null | undefined>(undefined);
  const [refreshing, setRefreshing] = useState(false);
  const [filters, setFilters] = useState<ArtifactFilters>(EMPTY_FILTERS);
  const [searchFilters, setSearchFilters] = useState<SearchFilters>({
    ...EMPTY_FILTERS,
    since: "",
    until: "",
  });
  // Bumped after any successful mutation so the registry section
  // refetches the post-mutation index instead of assuming the result.
  const [mutationNonce, setMutationNonce] = useState(0);
  const [registerOpen, setRegisterOpen] = useState(false);
  const [gcOpen, setGcOpen] = useState(false);

  // Registry fetch — debounced filter options, explicit nonce invalidation.
  const registryOptions = useDebouncedOptions(filters);
  const registryActive = filtersActive(filters);
  const [registryReport, setRegistryReport] = useState<ArtifactsExportReport | null>(null);
  const [registryLoading, setRegistryLoading] = useState(true);
  const [registryError, setRegistryError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setRegistryLoading(true);
    setRegistryError(null);
    fetchArtifactsExport(machine, registryOptions)
      .then((next) => {
        if (!cancelled) setRegistryReport(next);
      })
      .catch((e: unknown) => {
        if (!cancelled) setRegistryError(errorText(e));
      })
      .finally(() => {
        if (!cancelled) setRegistryLoading(false);
      });
    return () => {
      cancelled = true;
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- mutationNonce is the explicit invalidation signal after a mutation; the fetch is keyed on machine + options
  }, [machine, registryOptions, mutationNonce]);

  // Search state.
  const [searchQuery, setSearchQuery] = useState("");
  const [searchReport, setSearchReport] = useState<ArtifactsSearchReport | null>(null);
  const [searchSearched, setSearchSearched] = useState<string | null>(null);
  const [searchLoading, setSearchLoading] = useState(false);
  const [searchError, setSearchError] = useState<string | null>(null);

  const runSearch = useCallback(() => {
    const q = searchQuery.trim();
    if (q === "" || searchLoading) return;
    setSearchLoading(true);
    setSearchError(null);
    const options: ArtifactsReadOptions & { since?: string; until?: string } = {
      ...filtersToOptions(searchFilters),
    };
    // datetime-local values are local instants; the contract takes ISO.
    if (searchFilters.since !== "") {
      const date = new Date(searchFilters.since);
      if (!Number.isNaN(date.getTime())) options.since = date.toISOString();
    }
    if (searchFilters.until !== "") {
      const date = new Date(searchFilters.until);
      if (!Number.isNaN(date.getTime())) options.until = date.toISOString();
    }
    fetchArtifactsSearch(machine, q, options)
      .then((next) => {
        setSearchReport(next);
        setSearchSearched(q);
      })
      .catch((e: unknown) => setSearchError(errorText(e)))
      .finally(() => setSearchLoading(false));
  }, [machine, searchQuery, searchFilters, searchLoading]);

  // Verify state.
  const [verifyReport, setVerifyReport] = useState<ArtifactsVerifyReport | null>(null);
  const [verifyLoading, setVerifyLoading] = useState(false);
  const [verifyError, setVerifyError] = useState<string | null>(null);

  const runVerify = useCallback(() => {
    if (verifyLoading) return;
    setVerifyLoading(true);
    setVerifyError(null);
    fetchArtifactsVerify(machine)
      .then(setVerifyReport)
      .catch((e: unknown) => setVerifyError(errorText(e)))
      .finally(() => setVerifyLoading(false));
  }, [machine, verifyLoading]);

  useEffect(() => {
    let cancelled = false;
    setCap(undefined);
    artifactsCapability(machine).then((next) => {
      if (!cancelled) setCap(next);
    });
    return () => {
      cancelled = true;
    };
  }, [machine]);

  // The store refreshes on bridge traffic; a manual refresh covers the
  // case where the surface opened before the first resolution.
  useEffect(() => {
    if (state.status.kind === "loading") void refreshArtifacts(machine);
  }, [machine, state.status.kind]);

  const kinds =
    cap !== null && cap !== undefined && cap.kinds.length > 0
      ? cap.kinds
      : FALLBACK_KINDS;

  const refresh = useCallback(() => {
    setRefreshing(true);
    void refreshArtifacts(machine).finally(() => setRefreshing(false));
  }, [machine]);

  const onMutated = useCallback(() => {
    setMutationNonce((n) => n + 1);
    void refreshArtifacts(machine);
  }, [machine]);

  const canRegister = artifactsSupportsMutation(cap, "register") === true;
  const canGc = artifactsSupportsMutation(cap, "gc") === true;

  // The registry filter bar and the search filters share kind/pane/
  // created-by so they read as one control set; search adds its own
  // since/until bounds.
  const onFiltersChange = useCallback((next: ArtifactFilters) => {
    setFilters(next);
    setSearchFilters((prev) => ({ ...prev, ...next }));
  }, []);

  const onSearchFiltersChange = useCallback((next: SearchFilters) => {
    setSearchFilters(next);
    setFilters({
      kind: next.kind,
      paneId: next.paneId,
      createdBy: next.createdBy,
    });
  }, []);

  return (
    <ArtifactsSurfaceView
      status={state.status}
      report={state.report}
      reportError={state.reportError}
      refreshing={refreshing}
      filters={filters}
      searchFilters={searchFilters}
      kinds={kinds}
      canRegister={canRegister}
      canGc={canGc}
      registry={{
        active: registryActive,
        loading: registryLoading,
        error: registryError,
        report: registryReport,
      }}
      search={{
        query: searchQuery,
        loading: searchLoading,
        error: searchError,
        searched: searchSearched,
        report: searchReport,
      }}
      verify={{
        loading: verifyLoading,
        error: verifyError,
        report: verifyReport,
      }}
      onFiltersChange={onFiltersChange}
      onSearchFiltersChange={onSearchFiltersChange}
      onSearchQueryChange={setSearchQuery}
      onSearchSubmit={runSearch}
      onVerify={runVerify}
      onRefresh={refresh}
      onRegister={() => setRegisterOpen(true)}
      onGc={() => setGcOpen(true)}
      renderRowActions={(record) => (
        <ArtifactActions
          machine={machine}
          record={record}
          cap={cap}
          onMutated={onMutated}
        />
      )}
      registerDialog={
        registerOpen ? (
          <RegisterArtifactDialog
            machine={machine}
            kinds={kinds}
            onClose={() => setRegisterOpen(false)}
            onMutated={onMutated}
          />
        ) : null
      }
      gcDialog={
        gcOpen ? (
          <GcArtifactsDialog
            machine={machine}
            onClose={() => setGcOpen(false)}
            onMutated={onMutated}
          />
        ) : null
      }
    />
  );
}

/* ------------------------------- fixture ------------------------------ */

/**
 * JSON-friendly capability — `commands`/`mutationCommands` are `Set`s
 * in the domain model, which cannot cross the story-manifest boundary.
 */
export interface ArtifactsCapabilityFixture {
  contractOk: boolean;
  contract: string;
  version: string;
  read_only: boolean;
  commands: string[];
  mutationCommands: string[];
  kinds: string[];
  storageModes: string[];
}

function capFromFixture(f: ArtifactsCapabilityFixture): ArtifactsCapability {
  return {
    contractOk: f.contractOk,
    contract: f.contract,
    version: f.version,
    read_only: f.read_only,
    commands: new Set(f.commands),
    mutationCommands: new Set(f.mutationCommands),
    kinds: f.kinds,
    storageModes: f.storageModes,
  };
}

/** Field-level preset for the register dialog; presence opens it. */
export interface RegisterDialogFixture {
  path?: string;
  kind?: string;
  storage?: string;
  title?: string;
  paneId?: string;
  createdBy?: string;
  refs?: string;
  busy?: boolean;
  error?: string | null;
  record?: ArtifactRecord | null;
}

/** Field-level preset for the gc dialog; presence opens it. */
export interface GcDialogFixture {
  olderThan?: string;
  dryRun?: boolean;
  busy?: boolean;
  error?: string | null;
  report?: ArtifactsGcReport | null;
}

/** Field-level preset for a row mutation dialog; presence opens it on
 * the given record/action. */
export interface MutationDialogFixture {
  action: ArtifactRowAction;
  record: ArtifactRecord;
  targetKind?: ArtifactsDeliverTargetKind;
  paneId?: string;
  note?: string;
  force?: boolean;
  busy?: boolean;
  error?: string | null;
  result?: ArtifactMutationResult | null;
}

export interface ArtifactsSurfaceFixtureProps {
  status?: ArtifactsMachineStatus;
  /** Latest `export` report kept by the store (last-known registry). */
  report?: ArtifactsExportReport | null;
  reportError?: string | null;
  /** Capability probe result — `null` unavailable, absent = probing. */
  cap?: ArtifactsCapabilityFixture | null;
  refreshing?: boolean;
  filters?: ArtifactFilters;
  searchFilters?: SearchFilters;
  registry?: Partial<ArtifactsRegistrySlot>;
  search?: Partial<ArtifactsSearchSlot>;
  verify?: Partial<ArtifactsVerifySlot>;
  registerDialog?: RegisterDialogFixture | null;
  gcDialog?: GcDialogFixture | null;
  mutationDialog?: MutationDialogFixture | null;
}

/**
 * Fixture wrapper — mounts `ArtifactsSurfaceView` with canned slot
 * state and local dialog/form state so every view branch (loading,
 * unavailable+stale, filtered registry, search results, verify report,
 * all three dialogs) renders without `plugin_call`.
 */
export function ArtifactsSurfaceFixture({
  status = { kind: "ready", contract: "herdr-plugins.artifacts/v1", version: "0.9.0" },
  report = null,
  reportError = null,
  cap,
  refreshing = false,
  filters,
  searchFilters,
  registry,
  search,
  verify,
  registerDialog,
  gcDialog,
  mutationDialog,
}: ArtifactsSurfaceFixtureProps) {
  const [filtersState, setFiltersState] = useState<ArtifactFilters>(
    filters ?? { kind: "", paneId: "", createdBy: "" },
  );
  const [searchFiltersState, setSearchFiltersState] = useState<SearchFilters>(
    searchFilters ?? { kind: "", paneId: "", createdBy: "", since: "", until: "" },
  );
  const [query, setQuery] = useState(search?.query ?? "");

  const capability =
    cap === undefined ? undefined : cap === null ? null : capFromFixture(cap);
  const kinds =
    capability !== null &&
    capability !== undefined &&
    capability.kinds.length > 0
      ? capability.kinds
      : FALLBACK_KINDS;
  const canRegister = artifactsSupportsMutation(capability, "register") === true;
  const canGc = artifactsSupportsMutation(capability, "gc") === true;

  const [registerOpen, setRegisterOpen] = useState(registerDialog != null);
  const [registerFields, setRegisterFields] = useState<RegisterDialogFixture>(
    registerDialog ?? {},
  );
  const [gcOpen, setGcOpen] = useState(gcDialog != null);
  const [gcFields, setGcFields] = useState<GcDialogFixture>(gcDialog ?? {});

  const [rowDialog, setRowDialog] = useState<{
    record: ArtifactRecord;
    action: ArtifactRowAction;
  } | null>(
    mutationDialog != null
      ? { record: mutationDialog.record, action: mutationDialog.action }
      : null,
  );
  const [mutFields, setMutFields] = useState<MutationDialogFixture | null>(
    mutationDialog ?? null,
  );

  const onFiltersChange = (next: ArtifactFilters) => {
    setFiltersState(next);
    setSearchFiltersState((prev) => ({ ...prev, ...next }));
  };
  const onSearchFiltersChange = (next: SearchFilters) => {
    setSearchFiltersState(next);
    setFiltersState({ kind: next.kind, paneId: next.paneId, createdBy: next.createdBy });
  };

  const registryActive =
    filtersState.kind !== "" ||
    filtersState.paneId.trim() !== "" ||
    filtersState.createdBy !== "";

  const renderRowActions = (record: ArtifactRecord) => (
    <ArtifactActionsView
      machine="fixture"
      record={record}
      cap={capability}
      action={
        rowDialog !== null &&
        rowDialog.record.artifact_id === record.artifact_id
          ? rowDialog.action
          : null
      }
      onActionChange={(action) => {
        if (action === null) {
          setRowDialog(null);
          setMutFields(null);
          return;
        }
        setRowDialog({ record, action });
        setMutFields(
          mutationDialog != null &&
            mutationDialog.record.artifact_id === record.artifact_id &&
            mutationDialog.action === action
            ? mutationDialog
            : {
                action,
                record,
                targetKind: "agent",
                paneId: record.owner.pane_id ?? "",
                note: "",
                force: false,
                busy: false,
                error: null,
                result: null,
              },
        );
      }}
      onMutated={() => {}}
      renderDialog={({ action, record: dialogRecord, onClose }) =>
        mutFields !== null ? (
          <ArtifactMutationDialogView
            action={action}
            record={dialogRecord}
            targetKind={mutFields.targetKind ?? "agent"}
            paneId={mutFields.paneId ?? dialogRecord.owner.pane_id ?? ""}
            note={mutFields.note ?? ""}
            force={mutFields.force ?? false}
            busy={mutFields.busy ?? false}
            error={mutFields.error ?? null}
            result={mutFields.result ?? null}
            onTargetKindChange={(value) =>
              setMutFields((prev) =>
                prev === null ? prev : { ...prev, targetKind: value },
              )
            }
            onPaneIdChange={(value) =>
              setMutFields((prev) =>
                prev === null ? prev : { ...prev, paneId: value },
              )
            }
            onNoteChange={(value) =>
              setMutFields((prev) =>
                prev === null ? prev : { ...prev, note: value },
              )
            }
            onForceChange={(checked) =>
              setMutFields((prev) =>
                prev === null ? prev : { ...prev, force: checked },
              )
            }
            onClose={onClose}
            onSubmit={() => {}}
          />
        ) : null
      }
    />
  );

  return (
    <ArtifactsSurfaceView
      status={status}
      report={report}
      reportError={reportError}
      refreshing={refreshing}
      filters={filtersState}
      searchFilters={searchFiltersState}
      kinds={kinds}
      canRegister={canRegister}
      canGc={canGc}
      registry={{
        active: registryActive,
        loading: registry?.loading ?? false,
        error: registry?.error ?? null,
        report: registry?.report ?? null,
      }}
      search={{
        query,
        loading: search?.loading ?? false,
        error: search?.error ?? null,
        searched: search?.searched ?? null,
        report: search?.report ?? null,
      }}
      verify={{
        loading: verify?.loading ?? false,
        error: verify?.error ?? null,
        report: verify?.report ?? null,
      }}
      onFiltersChange={onFiltersChange}
      onSearchFiltersChange={onSearchFiltersChange}
      onSearchQueryChange={setQuery}
      onSearchSubmit={() => {}}
      onVerify={() => {}}
      onRefresh={() => {}}
      onRegister={() => setRegisterOpen(true)}
      onGc={() => setGcOpen(true)}
      renderRowActions={renderRowActions}
      registerDialog={
        registerOpen ? (
          <RegisterArtifactDialogView
            kinds={kinds}
            path={registerFields.path ?? ""}
            kind={registerFields.kind ?? ""}
            storage={registerFields.storage ?? ""}
            title={registerFields.title ?? ""}
            paneId={registerFields.paneId ?? ""}
            createdBy={registerFields.createdBy ?? ""}
            refs={registerFields.refs ?? ""}
            busy={registerFields.busy ?? false}
            error={registerFields.error ?? null}
            record={registerFields.record ?? null}
            onPathChange={(value) =>
              setRegisterFields((prev) => ({ ...prev, path: value }))
            }
            onKindChange={(value) =>
              setRegisterFields((prev) => ({ ...prev, kind: value }))
            }
            onStorageChange={(value) =>
              setRegisterFields((prev) => ({ ...prev, storage: value }))
            }
            onTitleChange={(value) =>
              setRegisterFields((prev) => ({ ...prev, title: value }))
            }
            onPaneIdChange={(value) =>
              setRegisterFields((prev) => ({ ...prev, paneId: value }))
            }
            onCreatedByChange={(value) =>
              setRegisterFields((prev) => ({ ...prev, createdBy: value }))
            }
            onRefsChange={(value) =>
              setRegisterFields((prev) => ({ ...prev, refs: value }))
            }
            onClose={() => setRegisterOpen(false)}
            onSubmit={() => {}}
          />
        ) : null
      }
      gcDialog={
        gcOpen ? (
          <GcArtifactsDialogView
            olderThan={gcFields.olderThan ?? ""}
            dryRun={gcFields.dryRun ?? true}
            busy={gcFields.busy ?? false}
            error={gcFields.error ?? null}
            report={gcFields.report ?? null}
            onOlderThanChange={(value) =>
              setGcFields((prev) => ({ ...prev, olderThan: value }))
            }
            onDryRunChange={(checked) =>
              setGcFields((prev) => ({ ...prev, dryRun: checked }))
            }
            onClose={() => setGcOpen(false)}
            onSubmit={() => {}}
          />
        ) : null
      }
    />
  );
}
