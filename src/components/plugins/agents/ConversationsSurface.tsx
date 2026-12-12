/*
 * Conversations surface (issue #374, ADR-0011 boundary): the host's
 * `rebuildup.conversations` plugin (`herdr-plugins.conversations/v1`
 * pinned at rebuildup/hoxay-plugins@d23205af, v0.9.0) owns the provider
 * transcript index (claude/codex/opencode). Session rows carry the
 * plugin's read-time verdicts verbatim — `status`/`error`,
 * `stale`/`stale_reason`, `transcript_present`/`events_present` — and
 * expand into paged event history (`history --cursor` byte offset) plus
 * a `search` box (`search --cursor` opaque token). Both cursors are
 * passed back verbatim; the client never parses them.
 *
 * Mutation surface: `index`/`refresh` are the only commands the v1
 * contract advertises in `mutation_commands`; the "Index now" action
 * is gated on `conversationsSupportsMutation` (local allowlist ∩
 * `mutation_commands` ∩ `commands`) and carries the bridge-maximum
 * 120s timeout. Indexing is non-destructive (plugin state only) so no
 * confirm dialog — progress and the plugin-reported
 * sessions_indexed/events_appended/skipped counts are shown honestly.
 * `show` (issue #457) resolves stable event/tool/turn references:
 * history event rows expand into a `show` detail scoped to the
 * session, gated on the capability `commands` list like the other
 * reads. `usage` stays unconsumed (issue #364). The v1 contract's
 * `mutation_commands` advertises only `index`/`refresh` — no other
 * mutations exist to gate.
 *
 * Issue #939 split: `ConversationsSurface` is the container (store +
 * capability probe + lazy history/show/search fetch orchestration);
 * `ConversationsSurfaceView` is the pure render; `ConversationsSurfaceFixture`
 * mounts the view with prop-driven slots for story evidence.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import {
  ChevronDownIcon,
  DatabaseIcon,
  MessagesSquareIcon,
  SearchIcon,
} from "lucide-react";

import { StatusBadge, type StatusBadgeStatus } from "../../ui/feedback/status-badge.tsx";
import { Button } from "../../ui/actions/button.tsx";
import { RefreshIcon } from "../../ui/actions/refresh-icon.tsx";
import { Input } from "../../ui/fields/input.tsx";
import { DialogPanel } from "../../ui/overlays/dialog.tsx";
import {
  SurfaceEmpty,
  SurfaceLoadingRows,
  SurfaceNote,
  SurfacePanelHeader,
} from "../surfaceLayout.tsx";
import { pushNotice } from "../../../shell/notifications/notices.ts";
import { cn } from "~/lib/prefs/shared.ts";
import {
  classifyConversationsError,
  conversationsCapability,
  conversationsErrorHint,
  conversationsShowRef,
  conversationsSupports,
  conversationsSupportsMutation,
  fetchConversationsHistory,
  fetchConversationsSearch,
  fetchConversationsShow,
  indexConversations,
  refreshConversations,
  useConversationsState,
  type ConversationsCapability,
  type ConversationsEvent,
  type ConversationsHistoryPage,
  type ConversationsMachineState,
  type ConversationsSearchResult,
  type ConversationsSession,
  type ConversationsShowPage,
  type ConversationsUnavailableReason,
} from "../../../shell/plugins/agent/conversations.ts";

const UNAVAILABLE_LABELS: Record<ConversationsUnavailableReason, string> = {
  not_installed: "conversations plugin not installed",
  disabled: "conversations plugin disabled",
  incompatible: "conversations contract incompatible",
  unreachable: "conversations host unreachable",
  error: "conversations unavailable",
};

/** Honest failure text: classified reason + plugin detail verbatim. */
function errorText(error: unknown): string {
  const classified = classifyConversationsError(error);
  const hint = conversationsErrorHint(error);
  const base = `${classified.reason}${classified.detail ? ` — ${classified.detail}` : ""}`;
  return hint !== null ? `${base} (${hint})` : base;
}

function formatTime(iso: string | null): string {
  if (iso === null) return "—";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleString();
}

function sessionStatus(
  status: string,
): StatusBadgeStatus {
  switch (status) {
    case "ok":
      return "ok";
    case "missing":
      return "warning";
    case "error":
      return "error";
    default:
      return "neutral";
  }
}

/* ------------------------------ event row ----------------------------- */

function eventSummary(event: ConversationsEvent): string {
  if (event.text !== null && event.text !== "") {
    return event.text_truncated ? `${event.text}…` : event.text;
  }
  if (event.tool_name !== null) {
    return `tool: ${event.tool_name}${event.tool_use_id !== null ? ` (${event.tool_use_id})` : ""}`;
  }
  if (event.subtype !== null) return `system: ${event.subtype}`;
  if (event.type === "turn") return "turn boundary";
  return event.type;
}

/** Stable expansion key for one event row inside a session's history —
 * the same identity the React `key` used (`event_id` else position). */
export function conversationsEventKey(
  sessionKey: string,
  event: ConversationsEvent,
  index: number,
): string {
  return `${sessionKey}:${event.event_id ?? index}`;
}

function EventRowView({
  event,
  onToggle,
  expanded,
}: {
  event: ConversationsEvent;
  /** When set the row becomes a disclosure button (issue #457 `show`). */
  onToggle?: (() => void) | undefined;
  expanded?: boolean | undefined;
}) {
  const body = (
    <>
      {onToggle !== undefined ? (
        <ChevronDownIcon
          aria-hidden
          className={cn(
            "size-3 shrink-0 text-muted-foreground transition-transform",
            !expanded && "-rotate-90",
          )}
        />
      ) : null}
      <span className="shrink-0 text-2xs text-muted-foreground">{event.type}</span>
      {event.turn_index !== null ? (
        <span className="shrink-0 text-muted-foreground/70">t{event.turn_index}</span>
      ) : null}
      {event.sidechain ? (
        <StatusBadge size="sm" status="neutral">
          sidechain
        </StatusBadge>
      ) : null}
      {event.is_error === true ? (
        <StatusBadge size="sm" status="error">
          error
        </StatusBadge>
      ) : null}
      <span className="shrink-0 text-muted-foreground">{formatTime(event.timestamp)}</span>
      <span className="min-w-0 flex-1 truncate text-muted-foreground">
        {eventSummary(event)}
      </span>
      {event.model !== null ? (
        <span className="shrink-0 text-muted-foreground/70">{event.model}</span>
      ) : null}
    </>
  );
  if (onToggle === undefined) {
    return <div className="flex min-w-0 items-center gap-2 rounded-sm px-1.5 py-1 text-xs">{body}</div>;
  }
  return (
    // oxlint-disable-next-line herdr-t3/no-raw-control -- composite disclosure row, same pattern as SessionRow
    <button
      type="button"
      aria-expanded={expanded}
      onClick={onToggle}
      className="flex w-full min-w-0 items-center gap-2 rounded-sm px-1.5 py-1 text-left text-xs outline-none hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring"
    >
      {body}
    </button>
  );
}

/* ------------------------------ show detail ---------------------------- */

/**
 * Resolved `show` slot for one expanded event row (issue #457). The
 * container fetches `show --ref <ref> --session-id <key>` lazily;
 * `undefined`/`loading` reads as resolving, `failed` renders the
 * classified error, `ready` renders the plugin page verbatim.
 */
export type ConversationsShowView =
  | { status: "loading" }
  | { status: "failed"; error: string }
  | { status: "ready"; page: ConversationsShowPage };

/**
 * `show` resolution for one event row (issue #457): the ref is derived
 * from the event (`tool:<id>` for tool events, `turn:<n>` for turn
 * boundaries, bare `event_id` otherwise) and scoped to the session so
 * paging/history context is preserved. `resolved.kind`, `matched`,
 * `truncated`, `selector_note` render verbatim — the client never
 * re-derives them.
 */
function ShowDetailView({
  slot,
  showRef,
}: {
  slot: ConversationsShowView | undefined;
  showRef: string;
}) {
  if (slot === undefined || slot.status === "loading") {
    return (
      <SurfaceLoadingRows
        label={`Resolving ${showRef}…`}
        rows={2}
        className="px-2 py-1 pl-6"
      />
    );
  }
  if (slot.status === "failed") {
    return (
      <SurfaceNote tone="error" className="px-2 py-1 pl-6">
        show failed: {slot.error}
      </SurfaceNote>
    );
  }
  const page = slot.page;
  const matched = page.matched ?? page.results.length;
  return (
    <div className="flex flex-col gap-0.5 pb-1 pl-4">
      <SurfaceNote className="px-1 py-0.5">
        show {page.ref ?? showRef} → {page.resolvedKind ?? "?"} · {matched} match
        {matched === 1 ? "" : "es"} across {page.sessions.length} session
        {page.sessions.length === 1 ? "" : "s"}
        {page.truncated ? " · truncated at the 200-result cap — narrow the session" : ""}
        {page.selector_note !== null ? ` · ${page.selector_note}` : ""}
      </SurfaceNote>
      {page.results.length === 0 ? (
        <SurfaceNote className="px-1 py-0.5">no matches</SurfaceNote>
      ) : (
        page.results.map((item, index) => (
          <div key={`${item.session_key}:${item.event?.event_id ?? index}`} className="flex flex-col">
            <div className="flex min-w-0 items-center gap-2 px-1.5 text-xs">
              <span className="shrink-0 truncate font-mono text-muted-foreground">
                {item.session_key}
              </span>
              {item.matched_fields.map((field) => (
                <span key={field} className="text-2xs text-muted-foreground">
                  {field}
                </span>
              ))}
            </div>
            {item.event !== null ? (
              <EventRowView event={item.event} />
            ) : (
              <SurfaceNote className="px-1.5 py-1">unparseable event</SurfaceNote>
            )}
          </div>
        ))
      )}
    </div>
  );
}

/* ---------------------------- session history -------------------------- */

const HISTORY_PAGE_LIMIT = 100;

/**
 * Resolved history slot for one expanded session. `ready` flattens the
 * paged `history` responses into `events` plus the LAST page's paging
 * meta (`hasMore`/`nextCursor`/`malformedLines`/`duplicatesSkipped`)
 * and `eventsPresent` resolved against the session entry — the same
 * values the container derived from `pages[last]`.
 */
export type ConversationsHistoryView =
  | { status: "loading" }
  | { status: "failed"; error: string }
  | {
      status: "ready";
      events: ConversationsEvent[];
      eventsPresent: boolean | null;
      hasMore: boolean;
      nextCursor: string | null;
      loadingMore: boolean;
      malformedLines: number;
      duplicatesSkipped: number;
      /** Later-page (`Load more`) failure note; first-page failure is `failed`. */
      loadError: string | null;
    };

function SessionHistoryView({
  session,
  slot,
  showEnabled,
  expandedEvents,
  showByEvent,
  onToggleEvent,
  onLoadMore,
}: {
  session: ConversationsSession;
  slot: ConversationsHistoryView | undefined;
  showEnabled: boolean;
  expandedEvents: ReadonlySet<string>;
  showByEvent: Readonly<Record<string, ConversationsShowView>>;
  onToggleEvent?: ((eventKey: string) => void) | undefined;
  onLoadMore?: (() => void) | undefined;
}) {
  if (slot === undefined || slot.status === "loading") {
    return <SurfaceLoadingRows label="Loading history…" rows={3} className="px-2 py-1" />;
  }
  if (slot.status === "failed") {
    return (
      <SurfaceNote tone="error" className="px-2 py-1">
        history failed: {slot.error}
      </SurfaceNote>
    );
  }
  const events = slot.events;
  return (
    <div className="flex flex-col gap-0.5 pb-1">
      {slot.eventsPresent === false ? (
        <SurfaceNote className="px-2 py-1">
          no event log on disk{session.status !== "ok" ? ` (status: ${session.status}${session.error !== null ? ` — ${session.error}` : ""})` : ""}
        </SurfaceNote>
      ) : events.length === 0 ? (
        <SurfaceNote className="px-2 py-1">no events</SurfaceNote>
      ) : (
        events.map((event, index) => {
          const eventKey = conversationsEventKey(session.key, event, index);
          // `show` is a read command — gated on the advertised commands
          // list only (issue #457); probing/older builds keep rows static.
          const showRef = showEnabled ? conversationsShowRef(event) : null;
          const open = expandedEvents.has(eventKey);
          return (
            <div key={event.event_id ?? `${session.key}-${index}`} className="flex flex-col">
              <EventRowView
                event={event}
                expanded={open}
                onToggle={
                  showRef !== null && onToggleEvent !== undefined
                    ? () => onToggleEvent(eventKey)
                    : undefined
                }
              />
              {open && showRef !== null ? (
                <ShowDetailView slot={showByEvent[eventKey]} showRef={showRef} />
              ) : null}
            </div>
          );
        })
      )}
      {slot.loadError !== null ? (
        <SurfaceNote tone="error" className="px-2 py-1">
          load failed: {slot.loadError}
        </SurfaceNote>
      ) : null}
      {slot.hasMore && slot.nextCursor !== null ? (
        <div className="flex items-center gap-2 px-2 py-1">
          <Button size="xs" variant="ghost" onClick={onLoadMore} disabled={slot.loadingMore}>
            {slot.loadingMore ? "Loading…" : "Load more"}
          </Button>
          <span className="text-2xs text-muted-foreground/70">
            {events.length} event{events.length === 1 ? "" : "s"} loaded
          </span>
        </div>
      ) : null}
      {slot.malformedLines > 0 || slot.duplicatesSkipped > 0 ? (
        <SurfaceNote className="px-2 py-1">
          page notes: {slot.malformedLines} malformed line
          {slot.malformedLines === 1 ? "" : "s"} skipped, {slot.duplicatesSkipped} duplicate
          {slot.duplicatesSkipped === 1 ? "" : "s"} dropped
        </SurfaceNote>
      ) : null}
    </div>
  );
}

/* ------------------------------ session row ---------------------------- */

function SessionRowView({
  session,
  expanded,
  showEnabled,
  history,
  expandedEvents,
  showByEvent,
  onToggleSession,
  onToggleEvent,
  onLoadMoreHistory,
}: {
  session: ConversationsSession;
  expanded: boolean;
  showEnabled: boolean;
  history: ConversationsHistoryView | undefined;
  expandedEvents: ReadonlySet<string>;
  showByEvent: Readonly<Record<string, ConversationsShowView>>;
  onToggleSession?: (() => void) | undefined;
  onToggleEvent?: ((eventKey: string) => void) | undefined;
  onLoadMoreHistory?: (() => void) | undefined;
}) {
  const paneId = session.identity?.pane_id ?? session.live?.pane_id ?? null;
  return (
    <div className="rounded-md border border-border/60">
      {/* oxlint-disable-next-line herdr-t3/no-raw-control -- composite disclosure row (chevron + badges), same pattern as AutomationsSurface rows */}
      <button
        type="button"
        aria-expanded={expanded}
        onClick={onToggleSession}
        className="flex w-full min-w-0 items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs outline-none hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring"
      >
        <ChevronDownIcon
          aria-hidden
          className={cn(
            "size-3 shrink-0 text-muted-foreground transition-transform",
            !expanded && "-rotate-90",
          )}
        />
        <MessagesSquareIcon className="size-3.5 shrink-0 text-muted-foreground" />
        <span className="min-w-0 flex-1">
          <span className="flex min-w-0 items-baseline gap-2">
            <span className="text-2xs text-muted-foreground">{session.provider}</span>
            <span className="truncate text-sm font-medium">{session.session_id}</span>
          </span>
          <span className="flex min-w-0 items-center gap-2 text-2xs text-muted-foreground/70">
            <span className="truncate">{session.cwd ?? "unknown cwd"}</span>
            <span className="shrink-0">
              {session.event_count ?? "?"} event{session.event_count === 1 ? "" : "s"}
            </span>
            <span className="shrink-0">last {formatTime(session.last_event_at)}</span>
            {paneId !== null ? <span className="shrink-0">{paneId}</span> : null}
          </span>
        </span>
        {session.stale ? (
          <StatusBadge size="sm" status="warning" title={session.stale_reason ?? undefined}>
            stale{session.stale_reason !== null ? `: ${session.stale_reason}` : ""}
          </StatusBadge>
        ) : null}
        {session.status !== "ok" ? (
          <StatusBadge size="sm" status={sessionStatus(session.status)}>
            {session.status}
            {session.error !== null ? `: ${session.error}` : ""}
          </StatusBadge>
        ) : null}
        {session.transcript_present === false ? (
          <StatusBadge size="sm" status="neutral">
            transcript missing
          </StatusBadge>
        ) : null}
      </button>
      {expanded ? (
        <SessionHistoryView
          session={session}
          slot={history}
          showEnabled={showEnabled}
          expandedEvents={expandedEvents}
          showByEvent={showByEvent}
          onToggleEvent={onToggleEvent}
          onLoadMore={onLoadMoreHistory}
        />
      ) : null}
    </div>
  );
}

/* ------------------------------- search -------------------------------- */

/** Resolved search-panel state — the container owns query + paged
 * results; the fixture injects the same shape. */
export interface ConversationsSearchView {
  query: string;
  /** First-page (`Search`) request in flight. */
  loading: boolean;
  /** `Load more` (cursor) request in flight. */
  loadingMore: boolean;
  error: string | null;
  /** The query the current `results` answered; null = never searched. */
  searched: string | null;
  results: ConversationsSearchResult[];
  hasMore: boolean;
  nextCursor: string | null;
  /** Sessions whose log was rewritten mid-scan (last page verbatim). */
  restartedSessions: string[];
}

export const EMPTY_CONVERSATIONS_SEARCH: ConversationsSearchView = {
  query: "",
  loading: false,
  loadingMore: false,
  error: null,
  searched: null,
  results: [],
  hasMore: false,
  nextCursor: null,
  restartedSessions: [],
};

const SEARCH_PAGE_LIMIT = 50;

function SearchResultRowView({ result }: { result: ConversationsSearchResult }) {
  const event = result.event;
  return (
    <div className="flex min-w-0 items-center gap-2 rounded-sm px-1.5 py-1 text-xs">
      <span className="shrink-0 truncate font-mono text-muted-foreground">
        {result.session_key}
      </span>
      {result.type !== null ? (
        <span className="shrink-0 text-2xs text-muted-foreground">{result.type}</span>
      ) : null}
      <span className="shrink-0 text-muted-foreground">{formatTime(result.timestamp)}</span>
      <span className="min-w-0 flex-1 truncate text-muted-foreground">
        {event !== null ? eventSummary(event) : result.event_id ?? "—"}
      </span>
      {result.matched_fields.map((field) => (
        <span key={field} className="text-2xs text-muted-foreground">
          {field}
        </span>
      ))}
    </div>
  );
}

function SearchPanelView({
  search,
  onQueryChange,
  onSubmitSearch,
  onLoadMoreSearch,
}: {
  search: ConversationsSearchView;
  onQueryChange?: ((query: string) => void) | undefined;
  onSubmitSearch?: (() => void) | undefined;
  onLoadMoreSearch?: (() => void) | undefined;
}) {
  return (
    <div className="flex flex-col gap-1 border-b border-border/60 px-2 py-2">
      <form
        className="flex items-center gap-1.5"
        onSubmit={(e) => {
          e.preventDefault();
          onSubmitSearch?.();
        }}
      >
        <Input
          size="sm"
          type="search"
          value={search.query}
          onChange={(e) => onQueryChange?.(e.target.value)}
          placeholder="Search indexed transcripts…"
          aria-label="Search conversations"
        />
        {/* Disabled submit drops to secondary: the default primary
            variant kept a prominent blue fill while disabled, reading
            as an enabled call to action (issue #480). */}
        <Button
          size="sm"
          type="submit"
          variant={search.loading || search.query.trim() === "" ? "secondary" : "default"}
          disabled={search.loading || search.query.trim() === ""}
        >
          <SearchIcon />
          {search.loading ? "Searching…" : "Search"}
        </Button>
      </form>
      {search.error !== null ? (
        <SurfaceNote tone="error">search failed: {search.error}</SurfaceNote>
      ) : null}
      {search.searched !== null ? (
        <div className="flex flex-col gap-0.5">
          {search.results.length === 0 && !search.loading ? (
            <SurfaceNote className="px-1 py-1">
              no matches for &quot;{search.searched}&quot;
            </SurfaceNote>
          ) : null}
          {search.results.map((result, index) => (
            <SearchResultRowView
              key={`${result.session_key}:${result.event_id ?? index}`}
              result={result}
            />
          ))}
          {search.hasMore && search.nextCursor !== null ? (
            <div>
              <Button
                size="xs"
                variant="ghost"
                onClick={onLoadMoreSearch}
                disabled={search.loadingMore}
              >
                {search.loadingMore ? "Loading…" : "Load more"}
              </Button>
            </div>
          ) : null}
          {search.restartedSessions.length > 0 ? (
            <SurfaceNote className="px-1">
              restarted sessions (log rewritten): {search.restartedSessions.join(", ")}
            </SurfaceNote>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

/* -------------------------------- surface ------------------------------ */

/** Props the pure view needs — the container resolves them from the
 * store + lazy-fetch slots; `ConversationsSurfaceFixture` injects them
 * directly (issue #939). `cap` is `undefined` while the capability
 * probe is in flight, `null` when probing failed. */
export interface ConversationsSurfaceViewProps {
  state: ConversationsMachineState;
  cap: ConversationsCapability | null | undefined;
  refreshing: boolean;
  indexBusy: boolean;
  search: ConversationsSearchView;
  expandedSessions: ReadonlySet<string>;
  /** Keyed by session key (current machine's slice). */
  historyBySession: Readonly<Record<string, ConversationsHistoryView>>;
  /** Event keys (`conversationsEventKey`) inside expanded sessions. */
  expandedEvents: ReadonlySet<string>;
  /** Keyed by event key (current machine's slice). */
  showByEvent: Readonly<Record<string, ConversationsShowView>>;
  onToggleSession?: ((sessionKey: string) => void) | undefined;
  onToggleEvent?: ((sessionKey: string, eventKey: string) => void) | undefined;
  onQueryChange?: ((query: string) => void) | undefined;
  onSubmitSearch?: (() => void) | undefined;
  onLoadMoreSearch?: (() => void) | undefined;
  onLoadMoreHistory?: ((sessionKey: string) => void) | undefined;
  onRefresh?: (() => void) | undefined;
  onIndexNow?: (() => void) | undefined;
}

export function ConversationsSurfaceView({
  state,
  cap,
  refreshing,
  indexBusy,
  search,
  expandedSessions,
  historyBySession,
  expandedEvents,
  showByEvent,
  onToggleSession,
  onToggleEvent,
  onQueryChange,
  onSubmitSearch,
  onLoadMoreSearch,
  onLoadMoreHistory,
  onRefresh,
  onIndexNow,
}: ConversationsSurfaceViewProps) {
  // `show` is a read command — gated on the advertised commands list
  // only (issue #457); probing/older builds simply keep rows static.
  const canIndex = conversationsSupportsMutation(cap, "index");
  const canShow = conversationsSupports(cap, "show") === true;

  return (
    <div className="flex h-full min-h-0 flex-col">
      <DialogPanel scrollAreaClassName="min-h-0 flex-1">
        <SurfacePanelHeader
          title="Conversations"
          description="Indexed provider transcripts (claude/codex/opencode) from the rebuildup.conversations plugin. Reads go through plugin_call; Index now rescans transcripts on the host and can take a while — it writes only plugin state."
          actions={
            <>
              {canIndex === true ? (
                <Button
                  size="icon-xs"
                  variant="ghost"
                  onClick={onIndexNow}
                  disabled={indexBusy}
                  title="Rescan provider transcripts and rebuild the index (plugin state only)"
                  aria-label="Index now"
                >
                  <DatabaseIcon className={indexBusy ? "animate-pulse" : undefined} />
                </Button>
              ) : null}
              <Button
                size="icon-xs"
                variant="ghost"
                onClick={onRefresh}
                disabled={refreshing}
                aria-label="Refresh conversations"
              >
                <RefreshIcon refreshing={refreshing} />
              </Button>
            </>
          }
        />

        <SearchPanelView
          search={search}
          onQueryChange={onQueryChange}
          onSubmitSearch={onSubmitSearch}
          onLoadMoreSearch={onLoadMoreSearch}
        />

        {state.status.kind === "loading" && state.sessions.length === 0 ? (
          <SurfaceLoadingRows label="Loading conversations…" />
        ) : null}
        {state.status.kind === "unavailable" ? (
          <SurfaceNote>
            {UNAVAILABLE_LABELS[state.status.reason]}
            {state.status.detail ? ` — ${state.status.detail}` : ""}
            {state.sessions.length > 0 ? " (showing last known sessions)" : ""}
          </SurfaceNote>
        ) : null}

        {state.status.kind === "ready" && state.sessions.length === 0 ? (
          <SurfaceEmpty
            title="No indexed sessions"
            description="Run Index now to scan provider transcripts."
          />
        ) : null}

        {state.sessions.length > 0 ? (
          <div className="flex flex-col gap-1">
            {state.sessions.map((session) => (
              <SessionRowView
                key={session.key}
                session={session}
                expanded={expandedSessions.has(session.key)}
                showEnabled={canShow}
                history={historyBySession[session.key]}
                expandedEvents={expandedEvents}
                showByEvent={showByEvent}
                onToggleSession={
                  onToggleSession !== undefined
                    ? () => onToggleSession(session.key)
                    : undefined
                }
                onToggleEvent={
                  onToggleEvent !== undefined
                    ? (eventKey) => onToggleEvent(session.key, eventKey)
                    : undefined
                }
                onLoadMoreHistory={
                  onLoadMoreHistory !== undefined
                    ? () => onLoadMoreHistory(session.key)
                    : undefined
                }
              />
            ))}
          </div>
        ) : null}
      </DialogPanel>
    </div>
  );
}

/* -------------------------------- container ---------------------------- */

const EMPTY_SESSION_SET: ReadonlySet<string> = new Set<string>();
const EMPTY_EVENT_SET: ReadonlySet<string> = new Set<string>();

function historyKey(machine: string, sessionKey: string): string {
  return `${machine}${sessionKey}`;
}

function showCacheKey(machine: string, eventKey: string): string {
  // `eventKey` already embeds the session key (`session.key:ref`).
  return `${machine}${eventKey}`;
}

/** Slot-write helper: merge a page into the accumulated `ready` slot. */
function historySlotFromPage(
  page: ConversationsHistoryPage,
  session: ConversationsSession,
  prev: Extract<ConversationsHistoryView, { status: "ready" }> | null,
): ConversationsHistoryView {
  return {
    status: "ready",
    events: prev !== null ? [...prev.events, ...page.events] : page.events,
    eventsPresent: page.events_present ?? session.events_present,
    hasMore: page.has_more,
    nextCursor: page.next_cursor,
    loadingMore: false,
    malformedLines: page.malformed_lines,
    duplicatesSkipped: page.duplicates_skipped,
    loadError: null,
  };
}

export function ConversationsSurface({ machine }: { machine: string }) {
  const state = useConversationsState(machine);
  // Capability probe results are keyed by machine so a switch reads as
  // "probing" (undefined) without a synchronous reset in the effect.
  const [capResult, setCapResult] = useState<{
    machine: string;
    cap: ConversationsCapability | null;
  } | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [indexBusy, setIndexBusy] = useState(false);
  // Expansion + lazy slots are keyed by machine (the fetch-state
  // keyed-by-request identity pattern, conformance-audit §4.5): a
  // machine switch reads as collapsed/fresh without a synchronous
  // reset inside an effect, and per-row expansion state resets on
  // unmount are preserved.
  const [expansion, setExpansion] = useState<{
    machine: string;
    sessions: ReadonlySet<string>;
    events: ReadonlySet<string>;
  }>({ machine, sessions: EMPTY_SESSION_SET, events: EMPTY_EVENT_SET });
  const expandedSessions =
    expansion.machine === machine ? expansion.sessions : EMPTY_SESSION_SET;
  const expandedEvents =
    expansion.machine === machine ? expansion.events : EMPTY_EVENT_SET;
  const [historyByKey, setHistoryByKey] = useState<
    Readonly<Record<string, ConversationsHistoryView>>
  >({});
  const [showByKey, setShowByKey] = useState<
    Readonly<Record<string, ConversationsShowView>>
  >({});
  const [searchResult, setSearchResult] = useState<{
    machine: string;
    view: ConversationsSearchView;
  }>({ machine, view: EMPTY_CONVERSATIONS_SEARCH });
  const searchView =
    searchResult.machine === machine ? searchResult.view : EMPTY_CONVERSATIONS_SEARCH;
  // Per-key fetch generation: collapse/delete bumps the seq so a late
  // result for a stale request is dropped — the `cancelled` flag
  // equivalent.
  const historySeq = useRef(new Map<string, number>());
  const showSeq = useRef(new Map<string, number>());

  const cap =
    capResult !== null && capResult.machine === machine
      ? capResult.cap
      : undefined;

  // The view's machine-scoped slices of the fetch caches.
  const historyBySession = (() => {
    const out: Record<string, ConversationsHistoryView> = {};
    for (const session of state.sessions) {
      if (!expandedSessions.has(session.key)) continue;
      const entry = historyByKey[historyKey(machine, session.key)];
      if (entry !== undefined) out[session.key] = entry;
    }
    return out;
  })();
  const showByEvent = (() => {
    const out: Record<string, ConversationsShowView> = {};
    for (const eventKey of expandedEvents) {
      const entry = showByKey[showCacheKey(machine, eventKey)];
      if (entry !== undefined) out[eventKey] = entry;
    }
    return out;
  })();

  useEffect(() => {
    let cancelled = false;
    conversationsCapability(machine).then((next) => {
      if (!cancelled) setCapResult({ machine, cap: next });
    });
    return () => {
      cancelled = true;
    };
  }, [machine]);

  const refresh = useCallback(() => {
    setRefreshing(true);
    void refreshConversations(machine).finally(() => setRefreshing(false));
  }, [machine]);

  const indexNow = useCallback(() => {
    setIndexBusy(true);
    void indexConversations(machine)
      .then(async (summary) => {
        // Plugin-reported counts only — skipped reasons stay plugin-side.
        pushNotice({
          kind: "info",
          title:
            `Index: ${summary.sessions_indexed} session${summary.sessions_indexed === 1 ? "" : "s"} indexed, ${summary.events_appended} event${summary.events_appended === 1 ? "" : "s"} appended` +
            (summary.skipped.length > 0
              ? `, ${summary.skipped.length} skipped (${[...new Set(summary.skipped.map((s) => s.reason))].join(", ")})`
              : ""),
        });
        await refreshConversations(machine);
      })
      .catch((e: unknown) => {
        pushNotice({
          kind: "error",
          title: "Index failed",
          body: errorText(e),
        });
      })
      .finally(() => setIndexBusy(false));
  }, [machine]);

  // The store refreshes on bridge traffic; a manual refresh covers the
  // case where the surface opened before the first resolution.
  useEffect(() => {
    if (state.status.kind === "loading") void refreshConversations(machine);
  }, [machine, state.status.kind]);

  const patchSearch = useCallback(
    (fn: (view: ConversationsSearchView) => ConversationsSearchView) => {
      setSearchResult((prev) =>
        prev.machine === machine ? { machine, view: fn(prev.view) } : prev,
      );
    },
    [machine],
  );

  const runSearch = useCallback(
    (cursor: string | undefined) => {
      const q = searchView.query.trim();
      if (q === "" || searchView.loading) return;
      if (cursor === undefined) {
        patchSearch((v) => ({ ...v, loading: true, error: null }));
      } else {
        patchSearch((v) => ({ ...v, loadingMore: true, error: null }));
      }
      void fetchConversationsSearch(machine, q, {
        limit: SEARCH_PAGE_LIMIT,
        ...(cursor !== undefined ? { cursor } : {}),
      })
        .then((page) => {
          patchSearch((v) => ({
            ...v,
            searched: q,
            results: cursor === undefined ? page.results : [...v.results, ...page.results],
            hasMore: page.has_more,
            nextCursor: page.next_cursor,
            restartedSessions: page.restarted_sessions,
            loading: false,
            loadingMore: false,
          }));
        })
        .catch((e: unknown) => {
          patchSearch((v) => ({
            ...v,
            error: errorText(e),
            loading: false,
            loadingMore: false,
          }));
        });
    },
    [machine, searchView.query, searchView.loading, patchSearch],
  );

  /** Locate the event behind an expansion key inside the current
   * machine's history slot (events only exist for expanded sessions).
   * `eventKey` is `sessionKey:<event_id|index>`. */
  const findHistoryEvent = useCallback(
    (sessionKey: string, eventKey: string): ConversationsEvent | null => {
      const slot = historyByKey[historyKey(machine, sessionKey)];
      if (slot === undefined || slot.status !== "ready") return null;
      const suffix = eventKey.startsWith(`${sessionKey}:`)
        ? eventKey.slice(sessionKey.length + 1)
        : eventKey;
      const index = Number(suffix);
      if (Number.isInteger(index) && index >= 0 && index < slot.events.length) {
        const candidate = slot.events[index];
        if (
          candidate !== undefined &&
          conversationsEventKey(sessionKey, candidate, index) === eventKey
        ) {
          return candidate;
        }
      }
      for (let i = 0; i < slot.events.length; i += 1) {
        const event = slot.events[i];
        if (
          event !== undefined &&
          conversationsEventKey(sessionKey, event, i) === eventKey
        ) {
          return event;
        }
      }
      return null;
    },
    [historyByKey, machine],
  );

  // Session disclosure + lazy history in one handler (event-handler
  // setState, no set-state-in-effect): expanding marks the
  // machine-namespaced key `loading` and fetches the first
  // `history` page; collapsing drops the entry and invalidates any
  // in-flight fetch — the `SessionHistory` mount/unmount + `cancelled`
  // semantics.
  const toggleSession = useCallback(
    (sessionKey: string) => {
      const session = state.sessions.find((s) => s.key === sessionKey);
      if (session === undefined) return;
      const key = historyKey(machine, sessionKey);
      if (expandedSessions.has(sessionKey)) {
        // Collapsing unmounts the history subtree — its per-event
        // expansion state and `show` slots reset with it.
        const eventPrefix = `${sessionKey}:`;
        const droppedEvents = [...expandedEvents].filter((k) =>
          k.startsWith(eventPrefix),
        );
        setExpansion((prev) => {
          const base = prev.machine === machine ? prev.sessions : EMPTY_SESSION_SET;
          const evBase = prev.machine === machine ? prev.events : EMPTY_EVENT_SET;
          const nextSessions = new Set(base);
          nextSessions.delete(sessionKey);
          const nextEvents = new Set(evBase);
          for (const eventKey of droppedEvents) nextEvents.delete(eventKey);
          return { machine, sessions: nextSessions, events: nextEvents };
        });
        const caches = droppedEvents.map((eventKey) =>
          showCacheKey(machine, eventKey),
        );
        for (const showCache of caches) {
          showSeq.current.set(showCache, (showSeq.current.get(showCache) ?? 0) + 1);
        }
        setShowByKey((prev) => {
          if (!caches.some((showCache) => showCache in prev)) return prev;
          const next: Record<string, ConversationsShowView> = { ...prev };
          for (const showCache of caches) delete next[showCache];
          return next;
        });
        historySeq.current.set(key, (historySeq.current.get(key) ?? 0) + 1);
        setHistoryByKey((prev) => {
          if (!(key in prev)) return prev;
          const next = { ...prev };
          delete next[key];
          return next;
        });
        return;
      }
      setExpansion((prev) => {
        const base = prev.machine === machine ? prev.sessions : EMPTY_SESSION_SET;
        return { machine, sessions: new Set(base).add(sessionKey), events: prev.events };
      });
      const seq = (historySeq.current.get(key) ?? 0) + 1;
      historySeq.current.set(key, seq);
      setHistoryByKey((prev) => ({ ...prev, [key]: { status: "loading" } }));
      void fetchConversationsHistory(machine, {
        sessionId: sessionKey,
        limit: HISTORY_PAGE_LIMIT,
      })
        .then((page) => {
          setHistoryByKey((prev) => {
            if (historySeq.current.get(key) !== seq) return prev;
            const current = prev[key];
            return {
              ...prev,
              [key]: historySlotFromPage(
                page,
                session,
                current !== undefined && current.status === "ready" ? current : null,
              ),
            };
          });
        })
        .catch((e: unknown) => {
          setHistoryByKey((prev) =>
            historySeq.current.get(key) === seq
              ? { ...prev, [key]: { status: "failed", error: errorText(e) } }
              : prev,
          );
        });
    },
    [machine, state.sessions, expandedSessions, expandedEvents],
  );

  const loadMoreHistory = useCallback(
    (sessionKey: string) => {
      const session = state.sessions.find((s) => s.key === sessionKey);
      const key = historyKey(machine, sessionKey);
      const slot = historyByKey[key];
      if (
        session === undefined ||
        slot === undefined ||
        slot.status !== "ready" ||
        slot.loadingMore ||
        slot.nextCursor === null
      ) {
        return;
      }
      const cursor = slot.nextCursor;
      const seq = historySeq.current.get(key) ?? 0;
      setHistoryByKey((prev) => {
        const current = prev[key];
        if (current === undefined || current.status !== "ready") return prev;
        return { ...prev, [key]: { ...current, loadingMore: true, loadError: null } };
      });
      void fetchConversationsHistory(machine, {
        sessionId: sessionKey,
        limit: HISTORY_PAGE_LIMIT,
        cursor,
      })
        .then((page) => {
          setHistoryByKey((prev) => {
            const current = prev[key];
            if (
              historySeq.current.get(key) !== seq ||
              current === undefined ||
              current.status !== "ready"
            ) {
              return prev;
            }
            return { ...prev, [key]: historySlotFromPage(page, session, current) };
          });
        })
        .catch((e: unknown) => {
          setHistoryByKey((prev) => {
            const current = prev[key];
            if (
              historySeq.current.get(key) !== seq ||
              current === undefined ||
              current.status !== "ready"
            ) {
              return prev;
            }
            return {
              ...prev,
              [key]: { ...current, loadError: errorText(e), loadingMore: false },
            };
          });
        });
    },
    [machine, state.sessions, historyByKey],
  );

  // Event disclosure + lazy `show` in one handler — same keyed-fetch
  // pattern as session history. The ref is re-derived from the event
  // (`conversationsShowRef` is pure) so the fetch arguments match the
  // row's.
  const toggleEvent = useCallback(
    (sessionKey: string, eventKey: string) => {
      // `eventKey` already embeds the session key — expansion entries
      // and the view's `showByEvent` lookups use it verbatim.
      if (expandedEvents.has(eventKey)) {
        setExpansion((prev) => {
          const base = prev.machine === machine ? prev.events : EMPTY_EVENT_SET;
          const next = new Set(base);
          next.delete(eventKey);
          return { machine, sessions: prev.sessions, events: next };
        });
        const key = showCacheKey(machine, eventKey);
        showSeq.current.set(key, (showSeq.current.get(key) ?? 0) + 1);
        setShowByKey((prev) => {
          if (!(key in prev)) return prev;
          const next = { ...prev };
          delete next[key];
          return next;
        });
        return;
      }
      const event = findHistoryEvent(sessionKey, eventKey);
      const ref = event !== null ? conversationsShowRef(event) : null;
      if (ref === null) return;
      setExpansion((prev) => {
        const base = prev.machine === machine ? prev.events : EMPTY_EVENT_SET;
        return { machine, sessions: prev.sessions, events: new Set(base).add(eventKey) };
      });
      const key = showCacheKey(machine, eventKey);
      const seq = (showSeq.current.get(key) ?? 0) + 1;
      showSeq.current.set(key, seq);
      setShowByKey((prev) => ({ ...prev, [key]: { status: "loading" } }));
      void fetchConversationsShow(machine, ref, { sessionId: sessionKey })
        .then((page) => {
          setShowByKey((prev) =>
            showSeq.current.get(key) === seq
              ? { ...prev, [key]: { status: "ready", page } }
              : prev,
          );
        })
        .catch((e: unknown) => {
          setShowByKey((prev) =>
            showSeq.current.get(key) === seq
              ? { ...prev, [key]: { status: "failed", error: errorText(e) } }
              : prev,
          );
        });
    },
    [machine, expandedEvents, findHistoryEvent],
  );

  return (
    <ConversationsSurfaceView
      state={state}
      cap={cap}
      refreshing={refreshing}
      indexBusy={indexBusy}
      search={searchView}
      expandedSessions={expandedSessions}
      historyBySession={historyBySession}
      expandedEvents={expandedEvents}
      showByEvent={showByEvent}
      onToggleSession={toggleSession}
      onToggleEvent={toggleEvent}
      onQueryChange={(query) => patchSearch((v) => ({ ...v, query }))}
      onSubmitSearch={() => runSearch(undefined)}
      onLoadMoreSearch={() => {
        if (searchView.nextCursor !== null) runSearch(searchView.nextCursor);
      }}
      onLoadMoreHistory={loadMoreHistory}
      onRefresh={refresh}
      onIndexNow={indexNow}
    />
  );
}

/* --------------------------------- fixture ----------------------------- */

const toSet = (value: unknown): ReadonlySet<string> => {
  if (value instanceof Set) return value as ReadonlySet<string>;
  return new Set(Array.isArray(value) ? (value as string[]) : []);
};

/**
 * Story fixture (issue #939): mounts the real view with prop-driven
 * slots. `expandedSessions`/`expandedEvents` behave like disclosure
 * clicks locally so chevron state stays honest; `historyBySession`/
 * `showByEvent`/`search` stay whatever the case injected — un-injected
 * expansions read as their `loading` slot. `cap.commands`/
 * `cap.mutationCommands` accept arrays for `conversationsSupports*`
 * parity with the Set-typed view.
 */
export function ConversationsSurfaceFixture(
  props: Omit<
    ConversationsSurfaceViewProps,
    "cap" | "expandedSessions" | "expandedEvents" | "historyBySession" | "showByEvent" | "search"
  > & {
    cap?:
      | (Omit<ConversationsCapability, "commands" | "mutationCommands"> & {
          commands?: Iterable<string> | ReadonlySet<string>;
          mutationCommands?: Iterable<string> | ReadonlySet<string>;
        })
      | null;
    expandedSessions?: readonly string[] | ReadonlySet<string>;
    expandedEvents?: readonly string[] | ReadonlySet<string>;
    historyBySession?: Readonly<Record<string, ConversationsHistoryView>>;
    showByEvent?: Readonly<Record<string, ConversationsShowView>>;
    search?: ConversationsSearchView;
  },
) {
  const [expandedSessions, setExpandedSessions] = useState<ReadonlySet<string>>(() =>
    toSet(props.expandedSessions),
  );
  const [expandedEvents, setExpandedEvents] = useState<ReadonlySet<string>>(() =>
    toSet(props.expandedEvents),
  );
  const [search, setSearch] = useState<ConversationsSearchView>(
    () => props.search ?? EMPTY_CONVERSATIONS_SEARCH,
  );
  const cap =
    props.cap === undefined || props.cap === null
      ? props.cap
      : {
          ...props.cap,
          commands: toSet(props.cap.commands),
          mutationCommands: toSet(props.cap.mutationCommands),
        } as ConversationsCapability;
  return (
    <ConversationsSurfaceView
      {...props}
      cap={cap}
      search={search}
      expandedSessions={expandedSessions}
      historyBySession={props.historyBySession ?? {}}
      expandedEvents={expandedEvents}
      showByEvent={props.showByEvent ?? {}}
      onToggleSession={(sessionKey) =>
        setExpandedSessions((prev) => {
          const next = new Set(prev);
          if (next.has(sessionKey)) next.delete(sessionKey);
          else next.add(sessionKey);
          return next;
        })
      }
      onToggleEvent={(_sessionKey, eventKey) =>
        setExpandedEvents((prev) => {
          // `eventKey` already embeds the session key — the same
          // identity the container stores.
          const next = new Set(prev);
          if (next.has(eventKey)) next.delete(eventKey);
          else next.add(eventKey);
          return next;
        })
      }
      onQueryChange={(query) => setSearch((v) => ({ ...v, query }))}
    />
  );
}
