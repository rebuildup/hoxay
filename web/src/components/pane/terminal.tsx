import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import {
  onHerdrEvent,
  onTerminalBell,
  onTerminalClipboard,
  onTerminalClosed,
  onTerminalData,
  onTerminalKeyboardProtocol,
  onTerminalMouseCapture,
  rpc,
  subscribeTerminal,
  terminalInput,
  terminalMouse,
  terminalScroll,
  terminalResize,
  unsubscribeTerminal,
} from "../../lib/client/api.ts";
import type {
  PaneLinkActivateResult,
  PaneLinkRegion,
  PaneLinkResolveResult,
} from "../../../../shared/protocol.ts";
import { cn } from "../../lib/prefs/shared.ts";
import { matchKeybind } from "../../lib/keybinds.ts";
import { Button } from "../ui/actions/button.tsx";
import { Input } from "../ui/fields/input.tsx";
import {
  getTerminalBackground,
  getTerminalSurfaceColors,
  loadTerminalBackgroundImage,
  onTerminalThemeChange,
} from "../../lib/prefs/theme.ts";
import { getTerminalSettings, onTerminalSettingsChange } from "../../lib/prefs/settings.ts";
import { createSelectionCopy } from "../../lib/clipboard/selection.ts";
import { registerPaneSurface, unregisterPaneSurface } from "../../lib/pane/surfaces.ts";
import { registerTerminalScrollProbe } from "../../lib/desktop/uiState.ts";
import { GhosttySession } from "../../lib/ghostty/session.ts";
import type { EngineEffect } from "../../../shared/ghostty/engine.ts";
import { awaitingInput } from "../../lib/ghostty/input/awaiting.ts";
import { AttachEgress, observeScrollTarget } from "../../lib/pane/operator.ts";
import { isMacPlatform } from "../../lib/prefs/shortcuts.ts";
import { deliverPanePaste } from "../../lib/clipboard/paste.ts";
import { getSelectionClipboard, setSelectionClipboard } from "../../lib/clipboard/selectionPasteboard.ts";
import { safeWebUrl } from "../../lib/pane/link/url.ts";
import { GhosttySurface } from "../../lib/ghostty/canvas/surface.ts";
import { registerMemoryProbe, registerMemoryShedder } from "../../lib/memory/budget.ts";
import {
  copyModeKey,
  copyRange,
  copySelectionRange,
  copyViewportTop,
  CopyRowAnchors,
  createCopyMode,
  invalidateCopyState,
  type CopyKey,
  type CopyModeEnv,
  type CopyModeState,
  type CopySearchState,
  type CopySelection,
} from "../../lib/model/scrollbackMode.ts";
import {
  scrollbarGrabOffset,
  scrollbarOffsetAt,
  scrollbarThumb,
  scrollbarVisible,
  type ScrollbarMetrics,
} from "../../lib/model/scrollbar.ts";
import type { ScreenRange, TextRow } from "../../../shared/ghostty/engine.ts";

/** the configured font family, or the --font-mono stack when unset */
function terminalFontFamily(): string {
  const configured = getTerminalSettings().fontFamily;
  if (configured) return configured;
  if (typeof document === "undefined") return "monospace";
  const probe = document.createElement("span");
  probe.style.display = "none";
  probe.style.fontFamily = "var(--font-mono)";
  document.body.append(probe);
  const family = getComputedStyle(probe).fontFamily;
  probe.remove();
  return family || "monospace";
}

function decodeBase64(data: string): Uint8Array {
  const binary = atob(data);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  return bytes;
}

/**
 * Bounds on attach bytes queued before the WASM surface exists (issue #499).
 * WASM compile is sub-second on a healthy machine; anything past these caps
 * means the surface will never arrive, so the attach is dropped rather than
 * letting the queue grow for the life of the pane.
 */
const PENDING_MAX_BYTES = 8 * 1024 * 1024;
const PENDING_MAX_FRAMES = 1024;

/**
 * The pane currently owning scrollback copy mode (issue #1265). Entering
 * copy mode on another pane exits this one first — herdr's
 * `enter_copy_mode` contract: one copy mode at a time, and the old mode
 * restores its entry offset. Module-scoped because PaneTerminal instances
 * are siblings with no shared parent state.
 */
let activeCopyModeExit: (() => void) | null = null;

/**
 * One attached herdr pane as a libghostty-vt terminal (ADR-0007). The attach
 * stream from the bridge is the truth; the engine keeps its own scrollback of
 * what streamed by, so a bridge reconnect loses nothing the user can still see
 * or edit. Input — keys, mouse, paste, IME commits, and the engine's own
 * replies to the program's queries — goes back through the same link; nothing
 * is resent automatically — whatever sits in the input line waits for the user
 * (Issue #5).
 */
export function PaneTerminal({
  machine,
  paneId,
  connected,
  className,
  label,
  writable = true,
  onOperatorIntent,
}: {
  machine: string;
  paneId: string;
  connected: boolean;
  className?: string;
  /** pane title used for the terminal input's accessible name (issue #115) */
  label?: string;
  /**
   * Whether this pane currently holds the writable AttachTerminal mode
   * (issue #571): only the pane the user is operating gets resize authority
   * and input; every other visible pane streams through read-only
   * ObserveTerminal so merely having the GUI open cannot pin pane sizes or
   * steal input/scroll arbitration from other clients. Focus changes
   * negotiate the mode on the live subscription — no detach gap.
   */
  writable?: boolean;
  /**
   * Operating intent reached this pane while it observes (issue #584):
   * keystrokes, IME commits, mouse presses, paste, link activation. The
   * host promotes the pane into the operator role; until `writable` flips
   * the attach-bound bytes wait in the egress buffer and flush in order —
   * nothing typed is lost across the mode negotiation.
   */
  onOperatorIntent?: () => void;
}) {
  const hostRef = useRef<HTMLDivElement>(null);
  const surfaceRef = useRef<GhosttySurface | null>(null);
  // #1423: cell pixel size for subscribe_terminal/terminal_resize — herdr
  // gates kitty graphics and pixel mouse on `cell_size.is_known()`. 0
  // until the surface has measured (same "unknown" the bridge used to
  // hardcode).
  const cellPx = () => {
    const m = surfaceRef.current?.cellMetrics();
    return m
      ? { w: Math.max(1, Math.round(m.cellW)), h: Math.max(1, Math.round(m.cellH)) }
      : { w: 0, h: 0 };
  };
  const mouseCaptureRef = useRef<boolean | null>(null);
  // Latest pane keyboard-protocol state (issue #1429) — events can arrive
  // before the WASM surface exists, so the value is kept in a ref and
  // applied on creation like mouseCaptureRef.
  const keyboardProtocolRef = useRef<{ flags: number; level: number } | null>(null);
  const sizeRef = useRef({ cols: 80, rows: 24 });
  // ResizeObserver fires per frame during a window drag; the engine grid
  // follows immediately, the pty resize rides the live link on the next
  // frame, and the committed grid (which drives re-subscribe) is only
  // updated on a short trailing delay (issue #213) — without it every
  // drag frame tore down and re-attached the terminal. The last size
  // always sends.
  const resizeTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingResize = useRef<{ cols: number; rows: number } | null>(null);
  // The pty resize rides the live attach link, so it only needs frame
  // coalescing — not the 120ms re-subscribe debounce. Sending it with the
  // debounce left the engine wrapping at the new width while the program
  // still laid out for the old one (mid-token wraps, staggered row
  // backgrounds on split/dock drags — issue #417 Windows leg).
  const resizeFrame = useRef(0);
  const pendingPtyResize = useRef<{ cols: number; rows: number } | null>(null);
  const gridCommitted = useRef(false);
  // Wheel events coalesce to one AttachScroll per animation frame with the
  // net line count (issue #213); inertial scrolling emits far more events
  // than the display can use.
  const wheelAccum = useRef<{
    lines: number;
    column: number | undefined;
    row: number | undefined;
    modifiers: number;
  } | null>(null);
  const wheelFrame = useRef(0);
  // Server-authoritative scroll offset for this pane (issues #433/#436):
  // `pane.scroll_changed` events and `pane.scroll` replies keep it fresh;
  // selection edge auto-scroll turns `scroll_request` into absolute
  // `offset_from_bottom` targets through it.
  const scrollInfo = useRef({ offset: 0, max: 0 });
  const gridRef = useRef({ cols: 0, rows: 0 });
  // Scrollbar chrome (issue #1398): `scrollUi` mirrors scrollInfo for
  // render; `scrollDragRef`/`scrollHover`/`scrollDragging` drive the
  // thumb drag + reveal. `scrollViewportToRef` reaches the effect-scoped
  // `pane.scroll` sender from the component-level drag listeners.
  const [scrollUi, setScrollUi] = useState({ offset: 0, max: 0 });
  const [scrollHover, setScrollHover] = useState(false);
  const [scrollDragging, setScrollDragging] = useState(false);
  const scrollDragRef = useRef<{
    grab: number;
    lastSentAt: number;
    lastOffset: number | null;
  } | null>(null);
  const scrollbarRef = useRef<HTMLDivElement>(null);
  const scrollViewportToRef = useRef<(target: number) => void>(() => {});
  // Fresh metrics for handlers — `scrollInfo`/`gridRef` are the live
  // refs (state lags a frame); identical shape to the render metrics.
  const liveScrollMetrics = (): ScrollbarMetrics => ({
    offsetFromBottom: scrollInfo.current.offset,
    maxOffsetFromBottom: scrollInfo.current.max,
    viewportRows: gridRef.current.rows,
  });
  // Scrollbar thumb drag (issue #1398) — herdr `PaneScrollbar`
  // chrome drag (mouse.rs): pointer position maps through the track
  // fraction to an absolute `offset_from_bottom`, sent via
  // `pane.scroll` at herdr's 33ms cadence with offset dedupe.
  useEffect(() => {
    if (!scrollDragging) return;
    const onMove = (event: PointerEvent) => {
      const drag = scrollDragRef.current;
      const el = scrollbarRef.current;
      if (!drag || !el) return;
      const rect = el.getBoundingClientRect();
      if (!(rect.height > 0)) return;
      const pos = (event.clientY - rect.top) / rect.height;
      const m: ScrollbarMetrics = {
        offsetFromBottom: scrollInfo.current.offset,
        maxOffsetFromBottom: scrollInfo.current.max,
        viewportRows: gridRef.current.rows,
      };
      const target = scrollbarOffsetAt(m, pos, drag.grab);
      if (target === null || target === drag.lastOffset) return;
      const now = Date.now();
      if (now - drag.lastSentAt < 33) return;
      drag.lastSentAt = now;
      drag.lastOffset = target;
      scrollViewportToRef.current(target);
    };
    const onUp = () => {
      scrollDragRef.current = null;
      setScrollDragging(false);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
    return () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
    };
  }, [scrollDragging]);
  const onScrollbarPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    const el = event.currentTarget;
    const rect = el.getBoundingClientRect();
    if (!(rect.height > 0)) return;
    const pos = (event.clientY - rect.top) / rect.height;
    const m = liveScrollMetrics();
    const grab = scrollbarGrabOffset(m, pos);
    if (grab === null) {
      // Track press — herdr jumps so the thumb centers on the pointer
      // (`scrollbar_offset_from_row`) and does not arm a drag.
      const target = scrollbarOffsetAt(m, pos, null);
      if (target !== null) scrollViewportToRef.current(target);
    } else {
      scrollDragRef.current = { grab, lastSentAt: 0, lastOffset: null };
      setScrollDragging(true);
    }
    event.preventDefault();
    event.stopPropagation();
  };
  // Mirrors `writable` for the surface callbacks (created once per pane);
  // the subscribe effect reads it so a focus flip never rebuilds the engine.
  const writableRef = useRef(writable);
  // Same pattern for the promotion callback: the egress gate and the
  // surface callbacks read the latest prop without rebuilding.
  const intentRef = useRef(onOperatorIntent);
  // Buffers attach-bound ops while the slot observes and flushes them in
  // order right after the writable subscribe frame (issue #584).
  const egressRef = useRef<AttachEgress | null>(null);
  const lastSentWritable = useRef<boolean | null>(null);
  const subscribedRef = useRef(false);
  const [grid, setGrid] = useState<{ cols: number; rows: number } | null>(null);
  const [closedReason, setClosedReason] = useState<string | null>(null);
  const [engineError, setEngineError] = useState<string | null>(null);
  const [takeover, setTakeover] = useState(false);
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchNeedle, setSearchNeedle] = useState("");
  const [matchCount, setMatchCount] = useState(0);
  const [bell, setBell] = useState(false);
  const bellTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  // The live screen's own "press a key" prompt, when the bottom rows show
  // one (issue #651): quoted verbatim in the badge so the user sees exactly
  // what the program is asking for.
  const [awaitingPrompt, setAwaitingPrompt] = useState<string | null>(null);
  // Vim-style copy mode (issue #1265): the model state lives in a ref (it
  // mutates per keystroke); `copyUi` is the render snapshot — cursor,
  // selection, search prompt and active match — repainted on every key.
  const copyRef = useRef<{ state: CopyModeState } | null>(null);
  const copyRowCache = useRef(new Map<number, TextRow | null>());
  const copyAnchors = useRef<CopyRowAnchors | null>(null);
  const copyGeo = useRef<{ cols: number; rows: number; altScreen: boolean } | null>(null);
  const [copyUi, setCopyUi] = useState<{
    cursor: { row: number; col: number };
    selection: CopySelection | null;
    searchPrompt: { text: string; cursor: number; direction: "forward" | "backward" } | null;
    search: CopySearchState | null;
    viewportTop: number;
    range: ScreenRange | null;
    metrics: { cols: number; rows: number; cellW: number; cellH: number } | null;
  } | null>(null);

  // The session and surface live for the pane's lifetime on screen: a bridge
  // reconnect re-subscribes the same engine instead of rebuilding it.
  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    setAwaitingPrompt(null);
    let disposed = false;
    let surface: GhosttySurface | null = null;
    let session: GhosttySession | null = null;
    let unregisterProbe: (() => void) | null = null;
    // App-wide WASM memory budget (issue #499): this pane's engine memory
    // counts toward the renderer budget; the surface's rebuildable caches
    // are shed under pressure.
    let offMemoryProbe: (() => void) | null = null;
    let offMemoryShedder: (() => void) | null = null;
    // Attach bytes that arrive while the WASM module compiles queue here and
    // flush in order once the surface exists — the stream is never dropped.
    // The queue is bounded (issue #499): if the surface never comes up
    // (compile failure, dead engine) the attach is dropped instead of
    // accumulating the whole stream in memory.
    const pending: Uint8Array[] = [];
    let pendingBytes = 0;
    let streamOverflow = false;
    const send = (bytes: Uint8Array) => {
      // encoded keys/mouse/paste, IME text and the engine's replies to the
      // program's queries are all stream bytes for the pane's pty
      if (bytes.length > 0) terminalInput(machine, paneId, bytes);
    };
    // Attach-egress gate (issue #584): while this pane observes, user
    // input promotes it and waits here in order; engine replies wait too
    // but never promote; hover and observe-mode wheel scrolls never reach
    // the pty at all. flush() runs right after each writable subscribe.
    const egress = new AttachEgress({
      writable: () => writableRef.current,
      intent: () => intentRef.current?.(),
    });
    egressRef.current = egress;
    // Re-read the screen's bottom rows for an input-wait prompt after every
    // attach frame (issue #651). The engine parses synchronously inside
    // write(), so the check always sees the newest screen; history() +
    // textOf() over four rows is a handful of wasm calls per frame.
    const refreshAwaiting = () => {
      const s = session;
      if (!s) return;
      // New stream bytes can prune scrollback rows, shifting the absolute
      // row indices copy mode addresses — drop the row-text cache so the
      // next motion reads fresh text (issue #1265).
      copyRowCache.current.clear();
      if (reconcileCopyMode()) syncCopyUi();
      try {
        setAwaitingPrompt(awaitingInput(s, sizeRef.current.cols));
      } catch {
        setAwaitingPrompt(null); // dead engine — onDead reports it
      }
    };
    // `pane.scroll` to an absolute offset — shared by selection edge
    // auto-scroll and observe-mode wheel scrolling (issue #584). Works on
    // observe panes: it is an RPC, not attach traffic.
    const scrollViewportTo = (target: number) => {
      void rpc<{ pane?: { scroll?: { offset_from_bottom?: number; max_offset_from_bottom?: number } | null } }>(
        "pane.scroll",
        { pane_id: paneId, offset_from_bottom: target },
        machine,
      )
        .then((res) => {
          const scroll = res?.pane?.scroll;
          if (!scroll) return;
          if (typeof scroll.offset_from_bottom === "number") {
            scrollInfo.current.offset = scroll.offset_from_bottom;
          }
          if (typeof scroll.max_offset_from_bottom === "number") {
            scrollInfo.current.max = scroll.max_offset_from_bottom;
          }
          setScrollUi({
            offset: scrollInfo.current.offset,
            max: scrollInfo.current.max,
          });
        })
        .catch(() => {});
    };
    scrollViewportToRef.current = scrollViewportTo;
    // Copy on select (issue #440): the surface reports selection *commits*
    // only; the setting is read live per commit so toggles apply to this
    // open pane without a rebuild, and writes are serialized so a delayed
    // write cannot clobber a newer copy.
    const copySelection = createSelectionCopy({
      enabled: () => getTerminalSettings().copyOnSelect,
      writeText: (text) => {
        const clipboard = navigator.clipboard;
        return clipboard ? clipboard.writeText(text) : Promise.resolve();
      },
      // issue #441: only a resolved write earns the copy-success tick on
      // the selection overlay — failures stay silent
      onCopied: () => surface?.notifySelectionCopied(),
    });

    // BEL → 900 ms dot (issue #752). Shared by the engine's `onBell`
    // effect and herdr's out-of-band `terminal_bell` frame (#1101) —
    // the wire `count` is a batch size, the dot only needs one ring.
    const ringBell = () => {
      setBell(true);
      if (bellTimer.current) clearTimeout(bellTimer.current);
      bellTimer.current = setTimeout(() => setBell(false), 900);
    };
    // OSC 52 clipboard writes (issue #1275 location routing, Ghostty
    // `NSPasteboard.ghostty(_:)`): `standard` -> system clipboard,
    // `selection` -> the app-global selection slot, `primary` ->
    // dropped (macOS/Windows have no primary selection; the macOS
    // apprt returns nil for it too). Shared by the engine's
    // `clipboardWrite` effect and herdr's out-of-band
    // `terminal_clipboard` frame (#1101) — the wire frame carries only
    // base64 bytes, no location or mime, so it maps to `standard`
    // text/plain like herdr's own client (`write_osc52_bytes` → system
    // clipboard).
    const applyClipboardWrite = (
      effect: Extract<EngineEffect, { type: "clipboardWrite" }>,
    ) => {
      const text = effect.contents.find((c) => c.mime.startsWith("text/"));
      if (!text) return;
      const decoded = new TextDecoder().decode(text.data);
      if (effect.location === "selection") {
        setSelectionClipboard(decoded);
      } else if (effect.location === "standard") {
        void navigator.clipboard?.writeText(decoded).catch(() => {});
      }
    };
    void GhosttySession.create({
      cols: sizeRef.current.cols,
      rows: sizeRef.current.rows,
      widths: "core",
      scrollbackLines: getTerminalSettings().scrollbackLines,
      // Engine replies to the program's queries: held with user input
      // while observing, flushed on promotion — but never an intent
      // themselves (issue #584).
      onReply: (bytes) => egress.reply(() => send(bytes), bytes.length),
      onBell: ringBell,
      onClipboardWrite: applyClipboardWrite,
    })
      .then((created) => {
        if (disposed) {
          created.dispose();
          return;
        }
        session = created;
        // Copy-report dialog (issue #429): expose a read-only handle to the
        // live engine's kept history so candidates come from the same text
        // the user sees. Unregistered on dispose — never a dead engine.
        registerPaneSurface(machine, paneId, {
          cols: () => sizeRef.current.cols,
          rows: () => sizeRef.current.rows,
          history: () => created.history(),
          textOf: (range) => created.textOf(range),
        });
        offMemoryProbe = registerMemoryProbe(`pane:${machine}:${paneId}`, () => created.memoryBytes());
        // Conformance observation (#238): rows scrolled above the bottom.
        unregisterProbe = registerTerminalScrollProbe(`${machine}\n${paneId}`, () => {
          const h = created.history();
          return h.scrollback - h.viewportTop;
        });
        const terminalSettings = getTerminalSettings();
        surface = new GhosttySurface(host, created, {
          session: created,
          colors: getTerminalSurfaceColors(),
          fontFamily: terminalFontFamily(),
          fontSize: terminalSettings.fontSize,
          ...(terminalSettings.lineHeight !== null
            ? { lineHeight: terminalSettings.lineHeight }
            : {}),
          onInput: (bytes) => egress.input(() => send(bytes), bytes.length),
          onSelectionCommit: copySelection,
          onPasteText: (text) => {
            // Paste is explicit operating intent: promote the pane even
            // though pane.send_input itself does not need the attach
            // (issue #584) — what follows a paste is typing.
            if (!writableRef.current) intentRef.current?.();
            // pane.send_input routes the body through herdr's
            // encode_api_text, which wraps \x1b[200~…\x1b[201~ iff the pane
            // enabled bracketed paste — the attach stream carries no mode
            // state, so the local engine could never bracket (issue #434,
            // herdr#6215). See deliverPanePaste for the full contract.
            deliverPanePaste(rpc, machine, paneId, text);
          },
          onSelectionPaste: () => {
            // `paste_from_selection` / middle-click `primary-paste`
            // (issue #1275): the selection clipboard is app-global and
            // host-owned — an empty slot is a no-op like Ghostty's
            // UNAVAILABLE clipboard read.
            const text = getSelectionClipboard();
            if (text === null || text.length === 0) return;
            if (!writableRef.current) intentRef.current?.();
            deliverPanePaste(rpc, machine, paneId, text);
          },
          onWriteFile: (text) => {
            // `write_*_file` emit=copy (issue #1276): an explicit user
            // copy — the same serialized ungated clipboard writer as
            // copy-mode yank (`yankSelection` below).
            yankSelection(text);
          },
          onSearchSelection: (text) => {
            // `search_selection` chord (issue #1414): Ghostty's
            // `start_search{needle}` — open the bar seeded with the
            // selection text and run the engine search immediately
            // (same shape as the input's onChange).
            setSearchNeedle(text);
            setSearchOpen(true);
            setMatchCount(surfaceRef.current?.search(text).length ?? 0);
          },
          onEndSearch: () => {
            // `end_search` chord (issue #1414): Ghostty's `end_search`
            // apprt action — same teardown as the × button/Escape.
            closeSearch();
          },
          onMouse: (event) =>
            egress.mouse(event.action, () => terminalMouse(machine, paneId, event)),
          onWheel: (event) => {
            // Wheel coalesces to one scroll per animation frame with the
            // net line count (issue #213). The mode is read at flush time:
            // a writable pane sends AttachScroll (server arbitrates
            // mouse-report vs scrollback); an observe pane moves the shared
            // viewport through `pane.scroll` instead — scrolling history
            // is viewing, not operating intent, so it must not promote
            // (issue #584). Panes whose program owns the mouse never reach
            // this branch: the engine encodes their wheel as mouse reports
            // through onInput, which is genuine input intent.
            const signed = event.direction === "down" ? event.lines : -event.lines;
            const acc = wheelAccum.current ?? {
              lines: 0,
              column: undefined,
              row: undefined,
              modifiers: event.modifiers,
            };
            acc.lines += signed;
            acc.column = event.column;
            acc.row = event.row;
            acc.modifiers = event.modifiers;
            wheelAccum.current = acc;
            if (wheelFrame.current === 0) {
              wheelFrame.current = requestAnimationFrame(() => {
                wheelFrame.current = 0;
                const pending = wheelAccum.current;
                wheelAccum.current = null;
                if (!pending || pending.lines === 0) return;
                if (writableRef.current) {
                  terminalScroll(machine, paneId, {
                    direction: pending.lines > 0 ? "down" : "up",
                    lines: Math.abs(pending.lines),
                    ...(pending.column !== undefined && pending.row !== undefined
                      ? { column: pending.column, row: pending.row }
                      : {}),
                    modifiers: pending.modifiers,
                  });
                  return;
                }
                const target = observeScrollTarget(scrollInfo.current, pending.lines);
                if (target !== null) scrollViewportTo(target);
              });
            }
          },
          onScrollRequest: (direction, lines) => {
            // Selection edge auto-scroll (issue #433): move the server's
            // authoritative viewport via `pane.scroll` — never the wheel
            // path, which the server would arbitrate into TUI mouse reports.
            const info = scrollInfo.current;
            const delta = direction === "up" ? lines : -lines;
            const target = Math.max(0, info.offset + delta);
            if (target === info.offset) return;
            scrollViewportTo(target);
          },
          // Keyboard scroll chords (issue #1255): same authoritative
          // `pane.scroll` path — works on observe panes without
          // promoting them.
          onScrollViewport: (rows) => scrollViewportTo(rows),
          // Ghostty's `super` chord table on macOS; the ctrl/shift table
          // elsewhere — keyed on the *host* OS, not the wasm target.
          isMac: isMacPlatform(),
          onResize: (cols, rows) => {
            sizeRef.current = { cols, rows };
            gridRef.current = { cols, rows };
            if (!gridCommitted.current) {
              // First measurement: commit at once so the initial subscribe
              // carries the real size — no resize RPC is needed yet.
              gridCommitted.current = true;
              setGrid({ cols, rows });
              return;
            }
            pendingResize.current = { cols, rows };
            if (resizeTimer.current) clearTimeout(resizeTimer.current);
            resizeTimer.current = setTimeout(() => {
              resizeTimer.current = null;
              const size = pendingResize.current;
              pendingResize.current = null;
              if (!size) return;
              setGrid((prev) =>
                prev && prev.cols === size.cols && prev.rows === size.rows ? prev : size,
              );
            }, 120);
            // Resize the pty on the next frame through the existing attach
            // link; the re-attach above still waits out the debounce.
            pendingPtyResize.current = { cols, rows };
            if (resizeFrame.current === 0) {
              resizeFrame.current = requestAnimationFrame(() => {
                resizeFrame.current = 0;
                const size = pendingPtyResize.current;
                pendingPtyResize.current = null;
                if (size) {
                  const px = cellPx();
                  terminalResize(machine, paneId, size.cols, size.rows, px.w, px.h);
                }
              });
            }
          },
          onDead: (error) => {
            setEngineError(error instanceof Error ? error.message : String(error));
          },
          ...(label ? { ariaLabel: `terminal ${label}` } : {}),
        });
        surfaceRef.current = surface;
        offMemoryShedder = registerMemoryShedder(`surface:${machine}:${paneId}`, () => surface?.shedCaches());
        if (mouseCaptureRef.current !== null) {
          surface.setMouseCapture(mouseCaptureRef.current);
        }
        if (keyboardProtocolRef.current !== null) {
          surface.setKeyboardProtocol(
            keyboardProtocolRef.current.flags,
            keyboardProtocolRef.current.level,
          );
        }
        surface.attach();
        pendingBytes = 0;
        for (const bytes of pending.splice(0)) surface.write(bytes);
        refreshAwaiting();
        // applyTheme is defined below in this effect; the .then callback runs
        // after the synchronous body, so the binding is initialized.
        applyTheme();
      })
      .catch((error: unknown) => {
        if (!disposed) setEngineError(error instanceof Error ? error.message : String(error));
      });

    const dataOff = onTerminalData((m, id, data) => {
      if (m !== machine || id !== paneId || streamOverflow) return;
      const bytes = decodeBase64(data);
      if (surfaceRef.current) {
        surfaceRef.current.write(bytes);
        refreshAwaiting();
        return;
      }
      pendingBytes += bytes.length;
      if (pendingBytes > PENDING_MAX_BYTES || pending.length >= PENDING_MAX_FRAMES) {
        streamOverflow = true;
        pending.length = 0;
        pendingBytes = 0;
        unsubscribeTerminal(machine, paneId);
        setEngineError("terminal stream overflow: surface unavailable");
        return;
      }
      pending.push(bytes);
    });
    // herdr MouseCapture (issue #169): the pane's program asked for mouse
    // reporting. Events can arrive before the WASM surface exists, so the
    // latest value is kept in a ref and applied on creation.
    const mouseCaptureOff = onTerminalMouseCapture((m, id, enabled) => {
      if (m !== machine || id !== paneId) return;
      mouseCaptureRef.current = enabled;
      surfaceRef.current?.setMouseCapture(enabled);
    });
    // herdr DirectTerminalKeyboardProtocol (issue #1429): the pane's
    // kitty keyboard flags + modifyOtherKeys level — pushed on attach and
    // on every change; the rendered stream cannot carry these sequences.
    const keyboardProtocolOff = onTerminalKeyboardProtocol((m, id, flags, level) => {
      if (m !== machine || id !== paneId) return;
      keyboardProtocolRef.current = { flags, level };
      surfaceRef.current?.setKeyboardProtocol(flags, level);
    });
    // herdr TerminalBell / Clipboard (issue #1101): out-of-band
    // ServerMessage variants herdr currently sends only to foreground
    // ClientShell clients (herdrdev/herdr#6381) — decoded and routed
    // here so they light the same bell dot / clipboard path the engine
    // effects use once upstream delivery lands. `count` is a batch
    // size; one ring per message is enough for the dot.
    const bellOff = onTerminalBell((m, id) => {
      if (m !== machine || id !== paneId) return;
      ringBell();
    });
    const clipboardOff = onTerminalClipboard((m, id, data) => {
      if (m !== machine || id !== paneId) return;
      applyClipboardWrite({
        type: "clipboardWrite",
        location: "standard",
        contents: [{ mime: "text/plain", data: decodeBase64(data) }],
      });
    });
    const closedOff = onTerminalClosed((m, id, reason) => {
      if (m !== machine || id !== paneId) return;
      setClosedReason(reason ?? "closed");
    });
    // `pane.scroll_changed` (issue #436): the server's viewport moved —
    // wheel, `pane.scroll`, or another client — so the surface re-projects
    // selection/search highlights onto the rows the blit actually shows.
    const scrollEventOff = onHerdrEvent((frame, m) => {
      if (m !== machine || frame.event !== "pane.scroll_changed") return;
      const data = frame.data as
        | { pane_id?: string; scroll?: { offset_from_bottom?: number; max_offset_from_bottom?: number; viewport_rows?: number } }
        | undefined;
      if (data?.pane_id !== paneId || !data.scroll) return;
      const scroll = data.scroll;
      if (typeof scroll.offset_from_bottom === "number") {
        scrollInfo.current.offset = scroll.offset_from_bottom;
      }
      if (typeof scroll.max_offset_from_bottom === "number") {
        scrollInfo.current.max = scroll.max_offset_from_bottom;
      }
      setScrollUi({
        offset: scrollInfo.current.offset,
        max: scrollInfo.current.max,
      });
      const viewportRows =
        typeof scroll.viewport_rows === "number" ? scroll.viewport_rows : gridRef.current.rows;
      // viewportRows is part of the invalidation contract — never feed a
      // guess of 0, that would drop selection on every event.
      if (viewportRows <= 0) return;
      surfaceRef.current?.hostScrollChanged({
        offsetFromBottom: scroll.offset_from_bottom ?? scrollInfo.current.offset,
        maxOffsetFromBottom: scroll.max_offset_from_bottom ?? scrollInfo.current.max,
        viewportRows,
      });
    });
    // Seed the scroll offset once so the first auto-scroll request targets
    // the real position instead of assuming the bottom.
    void rpc<{ snapshot?: { panes?: { pane_id: string; scroll?: { offset_from_bottom?: number; max_offset_from_bottom?: number } | null }[] } }>(
      "session.snapshot",
      {},
      machine,
    )
      .then((res) => {
        const pane = res?.snapshot?.panes?.find((p) => p.pane_id === paneId);
        const scroll = pane?.scroll;
        if (!scroll) return;
        if (typeof scroll.offset_from_bottom === "number") {
          scrollInfo.current.offset = scroll.offset_from_bottom;
        }
        if (typeof scroll.max_offset_from_bottom === "number") {
          scrollInfo.current.max = scroll.max_offset_from_bottom;
        }
        setScrollUi({
          offset: scrollInfo.current.offset,
          max: scrollInfo.current.max,
        });
        // Arm the surface's host-scroll contract from the snapshot too —
        // otherwise selection coordinates stay in engine viewport space
        // until the first `pane.scroll_changed` arrives (issue #1636).
        const vr = gridRef.current.rows;
        if (vr > 0) {
          surfaceRef.current?.hostScrollChanged({
            offsetFromBottom: scrollInfo.current.offset,
            maxOffsetFromBottom: scrollInfo.current.max,
            viewportRows: vr,
          });
        }
      })
      .catch(() => {});
    // Theme changes (appearance mode, Ghostty config edits, OS light/dark)
    // update the live terminal in place — scrollback and input state survive.
    const applyTheme = () => {
      const surface = surfaceRef.current;
      if (!surface) return;
      surface.setColors(getTerminalSurfaceColors());
      const bg = getTerminalBackground();
      surface.setBackgroundOpacity(bg.opacity);
      const image = bg.image;
      if (!image) {
        surface.setBackgroundImage(null);
        return;
      }
      void loadTerminalBackgroundImage(image.path).then((src) => {
        surface.setBackgroundImage(
          src === null
            ? null
            : {
                src,
                opacity: image.opacity ?? 1,
                position: image.position ?? "center",
                fit: image.fit ?? "contain",
                repeat: image.repeat ?? false,
              },
        );
      });
    };
    const themeOff = onTerminalThemeChange(applyTheme);
    // Font/scrollback settings apply to the live engine in place: the cell
    // grid is re-measured (pty resize follows through onResize) and the
    // scrollback limit moves without touching the herdr session.
    const settingsOff = onTerminalSettingsChange(() => {
      const s = getTerminalSettings();
      surfaceRef.current?.setFont({
        fontFamily: terminalFontFamily(),
        fontSize: s.fontSize,
        lineHeight: s.lineHeight,
      });
      try {
        session?.setScrollback(s.scrollbackLines);
      } catch {
        /* engine already dead; onDead reports it */
      }
    });
    // Cmd+F (and Ctrl+Shift+F) opens the pane's find bar; Cmd chords never
    // reach the pane anyway, and plain Ctrl+F stays the shell's forward-char.
    const onFindKey = (event: KeyboardEvent) => {
      if (copyRef.current) return; // copy mode owns every key (issue #1265)
      // `pane.find` resolves through the canonical registry
      // (shared/keybinds.json, #1287) — ⌘F / Ctrl+Shift+F.
      if (matchKeybind(event, "pane")?.action.id !== "pane.find") return;
      event.preventDefault();
      event.stopPropagation();
      setSearchOpen(true);
    };
    host.addEventListener("keydown", onFindKey, true);

    // ---- copy mode (issue #1265) ---------------------------------------
    // Vim-style scrollback review ported from herdr's copy_mode.rs onto
    // the local engine's kept history: motions, search and selection run
    // client-side because every leg's engine already holds the same text
    // (design note on #1265 — no pane.copy_motion/pane.copy_search RPCs).
    // Entry chord resolves through the canonical keybind registry
    // (`pane.scrollback_mode`, shared/keybinds.json — #1287). Observe
    // panes expose the same engine scrollback and copy mode never
    // sends input, so both pane kinds are eligible.
    // Copy-mode yank goes through the same serialized clipboard writer as
    // copy-on-select — failures are never reported as success.
    const yankSelection = createSelectionCopy({
      enabled: () => true,
      writeText: (text) => {
        const clipboard = navigator.clipboard;
        return clipboard ? clipboard.writeText(text) : Promise.resolve();
      },
    });
    // Row identity for copy mode is the engine's tracked grid refs —
    // see CopyRowAnchors in the model. Geometry changes still invalidate
    // outright because they change the coordinate space itself.
    // Returns true when the visible copy state changed, so per-frame
    // callers can skip a React repaint when nothing moved.
    const reconcileCopyMode = (): boolean => {
      const st = copyRef.current?.state;
      const s = session;
      if (!st || !s) return false;
      let changed = false;
      const env = copyEnv();
      const geo = copyGeo.current;
      const dims = { cols: sizeRef.current.cols, rows: sizeRef.current.rows };
      if (
        geo &&
        (geo.cols !== dims.cols || geo.rows !== dims.rows || geo.altScreen !== s.modes().altScreen)
      ) {
        copyGeo.current = { ...dims, altScreen: s.modes().altScreen };
        if (env) invalidateCopyState(st, env);
        // keep the anchors object — re-pin the post-invalidate rows
        // immediately (mirrors CopyModeHost.reconcile)
        copyAnchors.current?.clear();
        copyAnchors.current?.sync(st);
        copyRowCache.current.clear();
        changed = true;
      } else {
        copyGeo.current = { ...dims, altScreen: s.modes().altScreen };
      }
      const h = s.history();
      st.maxOffset = h.scrollback;
      const off = Math.max(0, Math.min(h.scrollback, h.scrollback - h.viewportTop));
      if (st.offsetFromBottom !== off) {
        st.offsetFromBottom = off;
        changed = true;
      }
      // Resolve every tracked row pin — deterministic remap on
      // growth/prune, component drop when a row was discarded. A moved
      // row invalidates the text-row cache (it is keyed by kept-row y).
      if (env && copyAnchors.current?.reconcile(st, env)) {
        copyRowCache.current.clear();
        changed = true;
      }
      return changed;
    };
    const copyEnv = (): CopyModeEnv | null => {
      const s = session;
      if (!s) return null;
      const h = s.history();
      const cache = copyRowCache.current;
      return {
        cols: sizeRef.current.cols,
        rows: sizeRef.current.rows,
        maxOffset: h.scrollback,
        textRows: (startY, endY) => {
          const out: (TextRow | null | undefined)[] = new Array(endY - startY).fill(undefined);
          let lo = -1;
          let hi = -1;
          for (let y = startY; y < endY; y++) {
            if (cache.has(y)) out[y - startY] = cache.get(y) ?? null;
            else {
              if (lo < 0) lo = y;
              hi = y;
            }
          }
          if (lo >= 0) {
            const rows = s.textRows(lo, hi + 1);
            for (let i = 0; i < rows.length; i++) cache.set(lo + i, rows[i] ?? null);
            for (let y = lo; y <= hi; y++) {
              if (out[y - startY] === undefined) out[y - startY] = cache.get(y) ?? null;
            }
          }
          return out as (TextRow | null)[];
        },
        textOf: (range) => s.textOf(range),
      };
    };
    const syncCopyUi = () => {
      const st = copyRef.current?.state;
      if (!st) {
        setCopyUi(null);
        return;
      }
      const env = copyEnv();
      setCopyUi({
        cursor: { ...st.cursor },
        selection: st.selection ? { ...st.selection } : null,
        searchPrompt: st.searchPrompt ? { ...st.searchPrompt } : null,
        search: st.search,
        viewportTop: copyViewportTop(st),
        range: env ? copySelectionRange(st, env) : null,
        metrics: surface?.cellMetrics() ?? null,
      });
    };
    const exitCopyMode = () => {
      const st = copyRef.current?.state;
      copyRef.current = null;
      copyRowCache.current.clear();
      copyAnchors.current?.clear();
      copyAnchors.current = null;
      copyGeo.current = null;
      surface?.setCursorSuppressed(false);
      if (activeCopyModeExit === exitCopyMode) activeCopyModeExit = null;
      // herdr restores the entry scroll offset on exit — NOT scroll-to-bottom.
      if (st) surface?.scrollTo(st.entryOffsetFromBottom);
      syncCopyUi();
    };
    const applyCopyEffect = (effect: ReturnType<typeof copyModeKey>) => {
      const st = copyRef.current?.state;
      if (!st) return;
      if (effect.type === "exit") {
        if (effect.copy) {
          const env = copyEnv();
          const range = env ? copyRange(st, env) : null;
          const text = env && range ? env.textOf(range) : null;
          if (text) yankSelection(text);
        }
        exitCopyMode();
        return;
      }
      if (effect.type === "scroll") {
        // scrollTo takes rows-above-bottom = offset_from_bottom directly.
        surface?.scrollTo(effect.offsetFromBottom);
      }
      syncCopyUi();
    };
    const copyKeyFromEvent = (event: KeyboardEvent): CopyKey | null => {
      const named: Record<string, string> = {
        Escape: "Escape",
        Enter: "Enter",
        Backspace: "Backspace",
        Delete: "Delete",
        ArrowLeft: "Left",
        ArrowRight: "Right",
        ArrowUp: "Up",
        ArrowDown: "Down",
        Home: "Home",
        End: "End",
        PageUp: "PageUp",
        PageDown: "PageDown",
      };
      if (event.ctrlKey && !event.metaKey && !event.altKey && event.key.length === 1) {
        return { kind: "ctrl", ch: event.key.toLowerCase() };
      }
      if (event.metaKey || event.ctrlKey || event.altKey) return null;
      const name = named[event.key];
      if (name) return { kind: "named", name };
      if (event.key.length === 1) return { kind: "char", ch: event.key };
      return null;
    };
    const onCopyModeKey = (event: KeyboardEvent) => {
      const st = copyRef.current?.state;
      if (!st) return;
      // Copy mode swallows every key — unrecognized ones are ignored,
      // matching herdr's modal contract.
      event.preventDefault();
      event.stopPropagation();
      const env = copyEnv();
      if (!env) return;
      // Reconcile with the engine each key (herdr state.rs copy-mode
      // reconcile): refresh maxOffset, sync the viewport offset to the
      // engine's actual scroll position, and resolve every tracked row
      // pin — deterministic remap on growth/prune, component drop when
      // a row was discarded.
      reconcileCopyMode();
      const key = copyKeyFromEvent(event);
      if (!key) {
        syncCopyUi();
        return;
      }
      const effect = copyModeKey(st, key, env);
      copyAnchors.current?.sync(st);
      applyCopyEffect(effect);
    };
    const onCopyModeEntry = (event: KeyboardEvent) => {
      if (copyRef.current || event.defaultPrevented) return;
      // `pane.scrollback_mode` resolves through the canonical registry
      // (shared/keybinds.json, #1287) — ⌘⇧B / Ctrl+Shift+B.
      if (matchKeybind(event, "pane")?.action.id !== "pane.scrollback_mode") return;
      const env = copyEnv();
      if (!env) return;
      event.preventDefault();
      event.stopPropagation();
      const h = session?.history();
      if (!h || !session) return;
      const offsetFromBottom = Math.max(0, Math.min(h.scrollback, h.scrollback - h.viewportTop));
      // herdr enter_copy_mode: visible terminal cursor -> its kept row,
      // else bottom row of the *viewport* at column 0.
      const cur = session.cursorState();
      const cursor = cur.visible
        ? { row: h.viewportTop + cur.y, col: cur.x }
        : { row: h.viewportTop + sizeRef.current.rows - 1, col: 0 };
      // One copy mode at a time (herdr enter_copy_mode): the previous
      // pane's mode exits and restores its entry offset before this one
      // captures state.
      activeCopyModeExit?.();
      activeCopyModeExit = exitCopyMode;
      copyGeo.current = {
        cols: sizeRef.current.cols,
        rows: sizeRef.current.rows,
        altScreen: session.modes().altScreen,
      };
      copyRef.current = {
        state: createCopyMode(env, {
          cursor,
          offsetFromBottom,
          alternateScreen: session.modes().altScreen,
        }),
      };
      const sess = session;
      copyAnchors.current = new CopyRowAnchors({
        track: (y) => sess.trackRow(y),
        resolve: (h) => sess.trackedRowY(h),
        set: (h, y) => sess.setTrackedRow(h, y),
        free: (h) => sess.freeTrackedRow(h),
      });
      copyAnchors.current.sync(copyRef.current.state);
      // herdr enter_copy_mode drops any live text selection — the copy
      // selection is the only selection while the mode is active.
      surface?.clearSelection();
      surface?.setCursorSuppressed(true);
      syncCopyUi();
    };
    host.addEventListener("keydown", onCopyModeKey, true);
    host.addEventListener("keydown", onCopyModeEntry, true);

    // ---- pane links (issue #113, docs/design/parity/herdr.md) -----------
    // herdr resolves links server-side from its own terminal state; this
    // surface only reports viewport cells. Hover debounces `pane.link.resolve`
    // for the pointer cursor; a press on a resolved region suppresses local
    // selection/mouse reports and `pane.link.activate` opens the target on
    // release. Older herdr without the methods simply never resolves, which
    // is the designed fallback — links stay inert, selection unaffected.
    const link = {
      regions: [] as PaneLinkRegion[],
      hyperlink: null as string | null,
      cell: null as { col: number; row: number } | null,
      token: 0,
      timer: null as ReturnType<typeof setTimeout> | null,
      pending: null as { col: number; row: number } | null,
    };
    const linkCell = (event: PointerEvent) =>
      surfaceRef.current?.cellAtClientPoint(event.clientX, event.clientY) ?? null;
    const clearLinkHover = () => {
      link.cell = null;
      link.hyperlink = null;
      link.regions = [];
      link.token += 1;
      if (link.timer) clearTimeout(link.timer);
      link.timer = null;
      surfaceRef.current?.setLinkHover(false);
    };
    const inLinkRegion = (cell: { col: number; row: number }) =>
      link.regions.some(
        (r) => r.row === cell.row && cell.col >= r.start_col && cell.col <= r.end_col,
      );
    const onLinkPointerMove = (event: PointerEvent) => {
      const cell = linkCell(event);
      if (
        !cell ||
        (link.cell !== null && link.cell.col === cell.col && link.cell.row === cell.row)
      ) {
        if (!cell) clearLinkHover();
        return;
      }
      link.cell = cell;
      const token = ++link.token;
      if (link.timer) clearTimeout(link.timer);
      link.timer = null;
      // OSC 8 hyperlinks resolve client-side from the local engine's
      // own refs — `pane.link.resolve` excludes them by design
      // (issue #1374). Activation still goes through `pane.link.activate`.
      const uri =
        surfaceRef.current?.hyperlinkUriAtViewportCell(cell.col, cell.row) ?? null;
      link.hyperlink = uri;
      if (uri !== null) {
        link.regions = [];
        surfaceRef.current?.setLinkHover(true);
        return;
      }
      link.timer = setTimeout(() => {
        link.timer = null;
        if (token !== link.token || !link.cell) return;
        const target = link.cell;
        void rpc<PaneLinkResolveResult>(
          "pane.link.resolve",
          { pane_id: paneId, col: target.col, viewport_row: target.row },
          machine,
        )
          .then((res) => {
            if (token !== link.token || !link.cell) return;
            link.regions = res?.regions ?? [];
            surfaceRef.current?.setLinkHover(link.regions.length > 0);
          })
          .catch(() => {
            if (token === link.token) link.regions = [];
          });
      }, 120);
    };
    const onLinkPointerLeave = () => clearLinkHover();
    const onLinkPointerDown = (event: PointerEvent) => {
      if (event.button !== 0) return;
      const cell = linkCell(event);
      if (!cell) return;
      const uri =
        surfaceRef.current?.hyperlinkUriAtViewportCell(cell.col, cell.row) ?? null;
      link.hyperlink = uri;
      if (!inLinkRegion(cell) && uri === null) return;
      // Suppress the surface's selection/mouse-report path for this press;
      // the wrapper's pane.focus mousedown is skipped too, so focus here.
      event.preventDefault();
      event.stopPropagation();
      link.pending = cell;
      surfaceRef.current?.focus();
      // Activating a link is an explicit action on the pane: promote it
      // into the operator role (issue #584).
      intentRef.current?.();
      void rpc("pane.focus", { pane_id: paneId }, machine).catch(() => {});
    };
    const onLinkPointerUp = (event: PointerEvent) => {
      const pending = link.pending;
      if (!pending) return;
      link.pending = null;
      const cell = linkCell(event);
      if (!cell || cell.col !== pending.col || cell.row !== pending.row) return;
      void rpc<PaneLinkActivateResult>(
        "pane.link.activate",
        { pane_id: paneId, col: cell.col, viewport_row: cell.row },
        machine,
      )
        .then((res) => {
          const url = res?.url;
          const safe = url ? safeWebUrl(url) : null;
          if (safe) window.open(safe, "_blank", "noopener,noreferrer");
        })
        .catch(() => {});
    };
    host.addEventListener("pointermove", onLinkPointerMove);
    host.addEventListener("pointerleave", onLinkPointerLeave);
    host.addEventListener("pointerdown", onLinkPointerDown, true);
    window.addEventListener("pointerup", onLinkPointerUp);

    return () => {
      disposed = true;
      dataOff();
      mouseCaptureOff();
      keyboardProtocolOff();
      bellOff();
      clipboardOff();
      closedOff();
      scrollEventOff();
      themeOff();
      settingsOff();
      host.removeEventListener("keydown", onFindKey, true);
      host.removeEventListener("keydown", onCopyModeKey, true);
      host.removeEventListener("keydown", onCopyModeEntry, true);
      if (activeCopyModeExit === exitCopyMode) activeCopyModeExit = null;
      copyRef.current = null;
      copyAnchors.current?.clear();
      copyAnchors.current = null;
      copyGeo.current = null;
      setCopyUi(null);
      host.removeEventListener("pointermove", onLinkPointerMove);
      host.removeEventListener("pointerleave", onLinkPointerLeave);
      host.removeEventListener("pointerdown", onLinkPointerDown, true);
      window.removeEventListener("pointerup", onLinkPointerUp);
      if (link.timer) clearTimeout(link.timer);
      surfaceRef.current?.setLinkHover(false);
      if (bellTimer.current) clearTimeout(bellTimer.current);
      if (resizeTimer.current) clearTimeout(resizeTimer.current);
      if (resizeFrame.current !== 0) cancelAnimationFrame(resizeFrame.current);
      pendingPtyResize.current = null;
      if (wheelFrame.current !== 0) cancelAnimationFrame(wheelFrame.current);
      surfaceRef.current = null;
      egressRef.current = null;
      unregisterPaneSurface(machine, paneId);
      unregisterProbe?.();
      offMemoryProbe?.();
      offMemoryShedder?.();
      surface?.dispose();
      session?.dispose();
    };
  }, [machine, paneId]);

  // Keep the input's accessible name tracking the pane title without
  // rebuilding the surface (issue #115).
  useEffect(() => {
    surfaceRef.current?.setAriaLabel(label ? `terminal ${label}` : "terminal input");
  }, [label]);

  // Keep writableRef/intentRef current before any effect that reads them
  // (declared above the subscribe effect so they run first on every commit).
  useEffect(() => {
    writableRef.current = writable;
    intentRef.current = onOperatorIntent;
  }, [writable, onOperatorIntent]);

  // (Re)subscribe once the surface has measured its grid and whenever the
  // bridge connection is up. The server queues input/resize until the attach
  // resolves and replays a full redraw. `writable` is deliberately NOT a
  // dependency: a focus flip is negotiated by the effect below instead of
  // tearing the subscription down.
  useEffect(() => {
    if (!connected || !grid) return;
    const px = cellPx();
    subscribeTerminal(machine, paneId, grid.cols, grid.rows, takeover, writableRef.current, px.w, px.h);
    lastSentWritable.current = writableRef.current;
    // Buffered input flushes only behind a writable subscribe — while the
    // slot still observes the ops would be dropped bridge-side anyway
    // (issue #584).
    if (writableRef.current) egressRef.current?.flush();
    subscribedRef.current = true;
    setClosedReason(null);
    return () => {
      subscribedRef.current = false;
      unsubscribeTerminal(machine, paneId);
    };
  }, [machine, paneId, connected, takeover, grid]);

  // Attach-mode negotiation (issue #571): the bridge re-subscribes the live
  // slot with the new `writable` flag, which re-opens the client-protocol
  // link as AttachTerminal or ObserveTerminal while preserving the slot,
  // its refcount and its op queue — input typed during the switch still
  // reaches the pane in order. Skipped until a subscription exists and only
  // sent on an actual mode change, so no redundant reference is taken.
  useEffect(() => {
    if (!subscribedRef.current || lastSentWritable.current === writable) return;
    const px = cellPx();
    subscribeTerminal(machine, paneId, gridRef.current.cols, gridRef.current.rows, takeover, writable, px.w, px.h);
    lastSentWritable.current = writable;
    // Promotion flush (issue #584): the writable subscribe frame precedes
    // every buffered op on the wire, so queued keystrokes/mouse reports
    // land on the new link in order — the first input of a promotion is
    // never lost.
    if (writable) egressRef.current?.flush();
  }, [machine, paneId, takeover, writable]);

  // The input-wait badge's convenience action (issue #651): Enter is what
  // the reported prompts expect (Vim hit-enter, less --More--). It is a
  // real keystroke — routed through the egress gate so an observe pane
  // promotes into the operator role first, exactly like typing (issue #584).
  const sendEnter = () => {
    const enter = new Uint8Array([0x0d]);
    egressRef.current?.input(() => terminalInput(machine, paneId, enter), enter.length);
  };

  const closeSearch = () => {
    setSearchOpen(false);
    surfaceRef.current?.search("");
    setMatchCount(0);
  };

  // Render-side scrollbar metrics — `scrollUi`/`grid` are the reactive
  // mirrors of `scrollInfo`/`gridRef` (issue #1398). Reveal: pane hover,
  // a non-live scroll position, or an active thumb drag.
  const scrollRenderMetrics: ScrollbarMetrics = {
    offsetFromBottom: scrollUi.offset,
    maxOffsetFromBottom: scrollUi.max,
    viewportRows: grid?.rows ?? gridRef.current.rows,
  };
  const scrollThumb = scrollbarThumb(scrollRenderMetrics);
  const showScrollbar =
    scrollbarVisible(scrollRenderMetrics) &&
    (scrollHover || scrollUi.offset > 0 || scrollDragging);

  return (
    <div
      className={cn("relative h-full w-full overflow-hidden", className)}
      onMouseEnter={() => setScrollHover(true)}
      onMouseLeave={() => setScrollHover(false)}
    >
      <div
        ref={hostRef}
        className="absolute inset-0"
        data-ui-terminal={`${machine}\n${paneId}`}
        data-pane-id={paneId}
      />
      {showScrollbar && scrollThumb && (
        // Pane scrollbar (issue #1398) — herdr's per-pane `▕`/`▐`
        // track+thumb at the pane's right edge. Thumb drag and track
        // click both resolve to absolute `offset_from_bottom` targets
        // via `pane.scroll`, matching `mouse.rs` PaneScrollbar.
        <div
          ref={scrollbarRef}
          className="absolute inset-y-0 right-0 z-[5] w-1.5 cursor-ns-resize touch-none"
          data-pane-scrollbar={paneId}
          onPointerDown={onScrollbarPointerDown}
        >
          <div
            className={cn(
              "absolute inset-x-0 rounded-full",
              scrollDragging ? "bg-foreground/50" : "bg-foreground/25",
            )}
            style={{
              top: `${scrollThumb[0] * 100}%`,
              height: `${Math.max(scrollThumb[1] * 100, 1.5)}%`,
              minHeight: "10px",
            }}
          />
        </div>
      )}
      {searchOpen && (
        <div className="absolute right-2 top-2 z-10 flex items-center gap-1 rounded-md border border-border bg-popover p-1 shadow-md">
          <Input
            autoFocus
            value={searchNeedle}
            onChange={(event) => {
              setSearchNeedle(event.target.value);
              setMatchCount(surfaceRef.current?.search(event.target.value).length ?? 0);
            }}
            onKeyDown={(event) => {
              if (event.key === "Enter") {
                event.preventDefault();
                surfaceRef.current?.searchStep(event.shiftKey ? "older" : "newer");
              } else if (event.key === "Escape") {
                event.preventDefault();
                closeSearch();
              }
            }}
            placeholder="Search"
            className="h-7 w-40"
          />
          <span className="min-w-8 text-center text-2xs text-muted-foreground">{matchCount}</span>
          <Button size="sm" variant="ghost" onClick={() => surfaceRef.current?.searchStep("older")}>↑</Button>
          <Button size="sm" variant="ghost" onClick={() => surfaceRef.current?.searchStep("newer")}>↓</Button>
          <Button size="sm" variant="ghost" onClick={closeSearch}>×</Button>
        </div>
      )}
      {bell && <span className="pointer-events-none absolute left-2 top-2 z-10 h-2 w-2 rounded-full bg-primary" />}
      {awaitingPrompt !== null && (
        // Top edge, not bottom: the prompt itself lives on the screen's
        // bottom rows, so a bottom overlay would cover the very text the
        // badge exists to make visible (issue #651).
        <div className="pointer-events-none absolute inset-x-0 top-2 z-10 flex justify-center">
          <div className="pointer-events-auto flex max-w-full items-center gap-2 rounded-md border border-border bg-popover/95 px-2.5 py-1.5 shadow-sm">
            <span className="min-w-0 truncate text-2xs text-muted-foreground">
              Program is waiting for input — <span className="text-foreground">{awaitingPrompt}</span>
            </span>
            <Button size="sm" variant="outline" onClick={sendEnter}>
              Send Enter
            </Button>
          </div>
        </div>
      )}
      {copyUi !== null && (() => {
        // Copy-mode overlay (issue #1265): cursor block, selection wash and
        // the `/`/`?` prompt, positioned in cell units over the canvas.
        const metrics = copyUi.metrics;
        if (!metrics) return null;
        const { cellW, cellH } = metrics;
        const segments: { top: number; left: number; width: number; height: number }[] = [];
        if (copyUi.range) {
          const { start, end } = copyUi.range;
          for (let y = start.y; y <= end.y; y++) {
            const vrow = y - copyUi.viewportTop;
            if (vrow < 0 || vrow >= metrics.rows) continue;
            const x0 = y === start.y ? start.x : 0;
            const x1 = y === end.y ? Math.min(end.x, metrics.cols - 1) : metrics.cols - 1;
            segments.push({
              top: vrow * cellH,
              left: x0 * cellW,
              width: (x1 - x0 + 1) * cellW,
              height: cellH,
            });
          }
        }
        const cursorRow = copyUi.cursor.row - copyUi.viewportTop;
        const showCursor = cursorRow >= 0 && cursorRow < metrics.rows;
        return (
          <div className="pointer-events-none absolute inset-0 z-10">
            {segments.map((seg) => (
              <div
                key={`${seg.top}:${seg.left}`}
                className="absolute bg-primary/25"
                style={{ top: seg.top, left: seg.left, width: seg.width, height: seg.height }}
              />
            ))}
            {(() => {
              // Search highlights (herdr renders every window match dim +
              // the current match bright).
              const search = copyUi.search;
              if (!search || search.matches.length === 0) return null;
              const rects = [];
              for (let i = 0; i < search.matches.length; i++) {
                const m = search.matches[i]!;
                const current = i === search.current;
                for (let y = m.start.row; y <= m.end.row; y++) {
                  const vrow = y - copyUi.viewportTop;
                  if (vrow < 0 || vrow >= metrics.rows) continue;
                  const x0 = y === m.start.row ? m.start.col : 0;
                  const x1 = y === m.end.row ? Math.min(m.end.col, metrics.cols - 1) : metrics.cols - 1;
                  rects.push(
                    <div
                      key={`m${i}:${y}`}
                      className={current ? "absolute bg-primary/20" : "absolute bg-primary/10"}
                      style={{
                        top: vrow * cellH,
                        left: x0 * cellW,
                        width: (x1 - x0 + 1) * cellW,
                        height: cellH,
                      }}
                    />,
                  );
                }
              }
              return rects;
            })()}
            {showCursor && (
              <div
                className="absolute border border-primary/80 bg-primary/30"
                style={{
                  top: cursorRow * cellH,
                  left: copyUi.cursor.col * cellW,
                  width: cellW,
                  height: cellH,
                }}
              />
            )}
            <div className="absolute left-2 top-2 flex items-center gap-2 rounded-md border border-border bg-popover/95 px-2 py-1 text-2xs text-muted-foreground shadow-sm">
              <span className="font-medium text-foreground">COPY</span>
              <span>v select · V lines · y copy · q quit</span>
            </div>
            {(copyUi.searchPrompt !== null || copyUi.search !== null) && (
              <div className="absolute left-1/2 top-2 flex -translate-x-1/2 items-center gap-1.5 rounded-md border border-border bg-popover px-2 py-1 text-2xs shadow-sm">
                <span className="text-muted-foreground">
                  {copyUi.searchPrompt?.direction === "backward" ? "?" : "/"}
                </span>
                <span className="font-mono text-foreground">
                  {copyUi.searchPrompt?.text ?? copyUi.search?.query ?? ""}
                </span>
                {copyUi.search !== null && copyUi.search.total > 0 && (
                  <span className="text-muted-foreground">
                    {copyUi.search.currentGlobal + 1}/{copyUi.search.total}
                  </span>
                )}
              </div>
            )}
          </div>
        );
      })()}
      {(closedReason !== null || engineError !== null) && (
        <div className="absolute inset-x-3 top-2 flex flex-col items-center gap-1.5">
          <span className="max-w-full truncate rounded-md border border-error/40 bg-popover/95 px-2.5 py-1 text-2xs text-error-foreground shadow-sm">
            {engineError !== null ? `terminal error: ${engineError}` : `terminal closed: ${closedReason}`}
          </span>
          {closedReason !== null && !takeover && closedReason.includes("attached client") && (
            <Button
              size="sm"
              variant="outline"
              className="h-auto max-w-full text-center whitespace-normal"
              onClick={() => setTakeover(true)}
            >
              Take over terminal
            </Button>
          )}
        </div>
      )}
    </div>
  );
}
