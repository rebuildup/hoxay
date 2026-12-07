/**
 * Minimal herdr RPC client.
 *
 * Wire protocol (herdr API schema, protocol 22 — see docs/upstream.md):
 * newline-delimited JSON over a unix socket (Windows: named pipe behind the
 * `herdr.sock` marker file). One request per connection; herdr closes the
 * socket after each answer. `events.subscribe` is the only long-lived call.
 *
 * Semantics are reimplemented from the proven Ovis bridge
 * (server/herdr/client.ts @ e16802a2f); see THIRD_PARTY_NOTICES.md.
 */
import { homedir } from "node:os";
import { join } from "node:path";
import { socketConnector, type Connector, type SocketHandlers } from "../part02/socket.ts";
import { metricTimed } from "../part02/metrics.ts";

const DEFAULT_TIMEOUT_MS = 10_000;
/**
 * Bound on events.subscribe reaching `subscription_started` (issue #649):
 * covers both a hung socket connect and a connected socket that never
 * answers the subscribe request. Without it a dead subscription looked
 * alive forever — `state.subscription` stayed non-null so nothing ever
 * reopened it, and all structure/status events silently stopped.
 */
export const SUBSCRIBE_START_TIMEOUT_MS = 30_000;
/** Per-line ceilings. herdr sets no finite max; these bound what we accept. */
export const LARGE_REPLY_BYTES = 64 * 1024 * 1024;
export const LINE_BYTES = 16 * 1024 * 1024;
const LARGE_REPLY_METHODS = new Set(["pane.read", "pane.selection.read", "session.snapshot"]);

export class HerdrError extends Error {
  readonly code: string;
  /**
   * Bounded structured extras (plugin contract error fields, issue #257).
   * Already sanitized/capped at the boundary that produced them.
   */
  readonly fields?: Record<string, unknown>;
  constructor(code: string, message: string, fields?: Record<string, unknown>) {
    super(message);
    this.name = "HerdrError";
    this.code = code;
    if (fields !== undefined) this.fields = fields;
  }
}

/** herdr's default socket: ~/.config/herdr on Unix, %APPDATA%\herdr on Windows. */
export function herdrSocketPath(env: Record<string, string | undefined> = process.env): string {
  if (env["HERDR_SOCKET"]) return env["HERDR_SOCKET"];
  if (process.platform === "win32") return `${env["APPDATA"] ?? ""}\\herdr\\herdr.sock`;
  return join(env["HOME"] ?? homedir(), ".config", "herdr", "herdr.sock");
}

/**
 * On Windows herdr.sock is a marker file (`pid:start`) and the server listens
 * on a named pipe of the same name: \\.\pipe\C:\Users\…\herdr.sock.
 */
export function socketAddress(socketPath: string): string {
  return process.platform === "win32" && !socketPath.startsWith("\\\\.\\pipe\\")
    ? `\\\\.\\pipe\\${socketPath}`
    : socketPath;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

let requestCounter = 0;
function nextId(): string {
  requestCounter += 1;
  return `ht3-${Date.now().toString(36)}-${requestCounter}`;
}

/**
 * Split a stream of bytes into JSON lines, enforcing a per-line byte ceiling.
 * `onLine` gets the decoded line and its byte length; `onOverflow` fires once
 * and ends the stream.
 */
export function makeLineReader(
  maxBytes: number,
  onLine: (line: string, bytes: number) => void,
  onOverflow: (bytes: number) => void,
): (chunk: Uint8Array) => void {
  let pending = new Uint8Array(0);
  let lineStart = 0;
  let overflowed = false;
  return (chunk) => {
    if (overflowed) return;
    const merged = new Uint8Array(pending.length - lineStart + chunk.length);
    merged.set(pending.subarray(lineStart));
    merged.set(chunk, pending.length - lineStart);
    pending = merged;
    lineStart = 0;
    for (;;) {
      const nl = pending.indexOf(0x0a, lineStart);
      if (nl === -1) break;
      const lineBytes = nl - lineStart;
      if (lineBytes > maxBytes) {
        overflowed = true;
        onOverflow(lineBytes);
        return;
      }
      const line = new TextDecoder().decode(pending.subarray(lineStart, nl));
      onLine(line, lineBytes);
      lineStart = nl + 1;
    }
    if (lineStart > 0 && lineStart === pending.length) {
      pending = new Uint8Array(0);
      lineStart = 0;
    } else if (lineStart > 64 * 1024) {
      pending = pending.slice(lineStart);
      lineStart = 0;
    }
    const buffered = pending.length - lineStart;
    if (buffered > maxBytes) {
      overflowed = true;
      onOverflow(buffered);
    }
  };
}

type Reply = { result: unknown } | { error: { code: string; message: string } };

/**
 * The reply to request `id` in a parsed line, or why the line is not one.
 * Envelope: object with string `id`, exactly one of `result`/`error`.
 * herdr 0.9.0/0.9.1 answered errors with an empty id or `<id>:sub:<n>:probe`;
 * one connection carries one request, so such an error can only answer it.
 */
function readReply(frame: unknown, id: string): Reply | string {
  if (!isRecord(frame)) return "not an object";
  const hasResult = Object.hasOwn(frame, "result");
  const hasError = Object.hasOwn(frame, "error");
  const replyId = frame["id"];
  const olderErrorId =
    hasError && !hasResult &&
    (replyId === "" || (typeof replyId === "string" && replyId.startsWith(`${id}:sub:`)));
  if (replyId !== id && !olderErrorId) return "reply to another request";
  if (hasResult === hasError) return hasResult ? "both result and error" : "neither result nor error";
  if (hasResult) return { result: frame["result"] };
  const error = frame["error"];
  if (!isRecord(error) || typeof error["code"] !== "string" || typeof error["message"] !== "string") {
    return "malformed error";
  }
  return { error: { code: error["code"], message: error["message"] } };
}

export interface RpcOptions {
  timeoutMs?: number;
  socketPath?: string;
  /** Transport override (e.g. SSH bridge); wins over socketPath. */
  connect?: Connector;
}

/**
 * One RPC call: open a connection, write one request line, read until the
 * matching reply, close. herdr closes the socket after each answer, so the
 * connection is never reused.
 */
export function herdrRpc<T = unknown>(
  method: string,
  params: Record<string, unknown>,
  options: RpcOptions = {},
): Promise<T> {
  const socketPath = options.socketPath ?? herdrSocketPath();
  const connect = options.connect ?? socketConnector(socketAddress(socketPath));
  const timeoutMs = options.timeoutMs ?? DEFAULT_TIMEOUT_MS;
  const id = nextId();

  return metricTimed("herdr.rpc", () => new Promise<T>((resolve, reject) => {
    let settled = false;
    let stream: { write(data: string | Uint8Array): unknown; end(): unknown } | null = null;
    let timer: ReturnType<typeof setTimeout> | null = null;

    const finish = (fn: () => void) => {
      if (settled) return;
      settled = true;
      if (timer) clearTimeout(timer);
      try {
        stream?.end();
      } catch {
        /* already closed */
      }
      fn();
    };

    timer = setTimeout(
      () => finish(() => reject(new HerdrError("timeout", `herdr ${method} timed out after ${timeoutMs}ms`))),
      timeoutMs,
    );

    const invalid = (reason: string, bytes: number) =>
      finish(() => reject(new HerdrError("bad_frame", `herdr sent an invalid reply to ${method} (${reason}, ${bytes} bytes)`)));

    const limit = LARGE_REPLY_METHODS.has(method) ? LARGE_REPLY_BYTES : LINE_BYTES;
    const onData = makeLineReader(limit, (line, _bytes) => {
      if (settled) return;
      let frame: unknown;
      try {
        frame = JSON.parse(line);
      } catch {
        invalid("unparseable frame", line.length);
        return;
      }
      const reply = readReply(frame, id);
      if (typeof reply === "string") invalid(reply, Buffer.byteLength(line));
      else if ("error" in reply) finish(() => reject(new HerdrError(reply.error.code, reply.error.message)));
      else finish(() => resolve(reply.result as T));
    }, (bytes) => invalid(`over the ${limit}-byte line limit`, bytes));

    const request = `${JSON.stringify({ id, method, params })}\n`;
    const handlers: SocketHandlers = {
      data: (chunk) => onData(chunk),
      error: (err) => {
        finish(() => reject(new HerdrError("socket_error", err.message)));
      },
      close: () => {
        finish(() => reject(new HerdrError("closed", `herdr closed the connection before answering ${method}`)));
      },
    };
    connect(handlers).then((s) => {
      stream = s;
      if (settled) {
        try {
          s.end();
        } catch {
          /* already closed */
        }
        return;
      }
      try {
        s.write(request);
      } catch (error) {
        finish(() => reject(new HerdrError("socket_error", (error as Error)?.message ?? "herdr socket error")));
      }
    }, (err: Error) =>
      finish(() => reject(new HerdrError("connect_failed", `cannot reach herdr at ${socketPath}: ${err.message}`))));
  }), { method });
}

export interface EventFrame {
  event?: string;
  data?: Record<string, unknown>;
  [key: string]: unknown;
}

export interface SubscribeHandlers {
  onEvent: (frame: EventFrame) => void;
  onStarted?: () => void;
  onError?: (err: Error) => void;
  onClose?: () => void;
}

export interface Subscription {
  close: () => void;
}

/**
 * Long-lived `events.subscribe` connection. Streams `{event, data}` frames
 * until closed. Reopen with the full subscription set after a drop — a second
 * subscribe on the same connection is ignored by herdr.
 */
export function subscribeEvents(
  subscriptions: Record<string, unknown>[],
  handlers: SubscribeHandlers,
  connect?: Connector,
  socketPath: string = herdrSocketPath(),
  startTimeoutMs: number = SUBSCRIBE_START_TIMEOUT_MS,
): Subscription {
  const open = connect ?? socketConnector(socketAddress(socketPath));
  let closed = false;
  let stream: { write(data: string | Uint8Array): unknown; end(): unknown } | null = null;
  let started = false;
  const id = nextId();

  const clearStartTimer = () => {
    if (startTimer !== null) {
      clearTimeout(startTimer);
      startTimer = null;
    }
  };
  let startTimer: ReturnType<typeof setTimeout> | null = null;

  const invalid = (reason: string, bytes: number) => {
    if (closed) return;
    closed = true;
    clearStartTimer();
    try {
      handlers.onError?.(new HerdrError("bad_frame", `herdr sent an invalid events.subscribe frame (${reason}, ${bytes} bytes)`));
    } finally {
      try {
        stream?.end();
      } catch {
        /* already closed */
      }
      handlers.onClose?.();
    }
  };

  // Start bound (issue #649): until `subscription_started` arrives the
  // subscription is not real — fail it like a connect error so the
  // session's recovery path (snapshot refetch + reopen) engages instead
  // of leaving a silently dead subscription installed.
  const failStart = (err: Error) => {
    if (closed || started) return;
    closed = true;
    clearStartTimer();
    try {
      handlers.onError?.(err);
    } finally {
      try {
        stream?.end();
      } catch {
        /* already closed */
      }
      handlers.onClose?.();
    }
  };
  startTimer = setTimeout(() => {
    startTimer = null;
    failStart(
      new HerdrError("timeout", `events.subscribe did not start within ${startTimeoutMs}ms`),
    );
  }, startTimeoutMs);
  startTimer.unref?.();

  const onData = makeLineReader(LINE_BYTES, (line, bytes) => {
    if (closed) return;
    let frame: unknown;
    try {
      frame = JSON.parse(line);
    } catch {
      invalid("unparseable frame", bytes);
      return;
    }
    // Before `started`, frames are the subscribe reply; after, a string
    // `event` marks an event frame whatever else it carries.
    const isEvent = started && isRecord(frame) && typeof frame["event"] === "string";
    if (!started || (!isEvent && isRecord(frame) && Object.hasOwn(frame, "error"))) {
      const reply = readReply(frame, id);
      if (typeof reply === "string") invalid(reply, bytes);
      else if ("error" in reply) handlers.onError?.(new HerdrError(reply.error.code, reply.error.message));
      else if (started || !isRecord(reply.result) || reply.result["type"] !== "subscription_started") {
        invalid("unexpected acknowledgement", bytes);
      } else {
        started = true;
        clearStartTimer();
        handlers.onStarted?.();
      }
      return;
    }
    if (!isRecord(frame) || typeof frame["event"] !== "string" || !isRecord(frame["data"])) {
      invalid("malformed event", bytes);
      return;
    }
    handlers.onEvent(frame as EventFrame);
  }, (bytes) => invalid(`over the ${LINE_BYTES}-byte line limit`, bytes));

  open({
    data: (chunk) => onData(chunk),
    error: (err) => {
      if (!closed) handlers.onError?.(new HerdrError("socket_error", err.message));
    },
    close: () => {
      if (!closed) {
        closed = true;
        clearStartTimer();
        handlers.onClose?.();
      }
    },
  })
    .then((s) => {
      stream = s;
      if (closed) {
        try {
          s.end();
        } catch {
          /* already closed */
        }
        return;
      }
      s.write(
        new TextEncoder().encode(
          `${JSON.stringify({ id, method: "events.subscribe", params: { subscriptions } })}\n`,
        ),
      );
    })
    .catch((err: Error) => {
      handlers.onError?.(new HerdrError("connect_failed", err.message));
      if (!closed) {
        closed = true;
        clearStartTimer();
        handlers.onClose?.();
      }
    });

  return {
    close() {
      if (closed) return;
      closed = true;
      clearStartTimer();
      try {
        stream?.end();
      } catch {
        /* already closed */
      }
    },
  };
}
