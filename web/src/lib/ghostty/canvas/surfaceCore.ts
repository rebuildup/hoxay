/**
 * DOM-free terminal surface state machine (issue #301, contract
 * `terminal-surface@1`): the orchestration half of `GhosttySurface`
 * extracted from `surface.ts` so the same decisions run in the Electron
 * shell today and in the Rust `terminal-surface` crate / GPUI view
 * tomorrow. `surface.ts` keeps only DOM wiring — it translates
 * PointerEvent/KeyboardEvent/ClipboardEvent and layout rectangles into
 * the plain inputs below and executes the returned `SurfaceEffect`s.
 *
 * Responsibilities (per #294's scene.ts split):
 * - state processing: scroll offset, selection, drag/hover/pending-motion,
 *   click counting, IME composition anchor, cursor blink phase, dead/
 *   disposed guards — all live here;
 * - decisions: which bytes/reports/callbacks an event produces, via the
 *   injected `GhosttySession` and the `inputPolicy`/`keys` helpers;
 * - effects: every observable consequence is an explicit `SurfaceEffect`
 *   the host applies — input bytes, structured mouse/wheel reports,
 *   renderer ops, host callbacks, timers. Nothing here touches the DOM,
 *   `requestAnimationFrame`, `setTimeout`, or Electron.
 */
import type { GhosttySession } from "../session.ts";
import type { GhosttyThemeColors } from "../colors.ts";
import { engineColors } from "../colors.ts";
import { matchKeybindStroke, type MatchedKeybind } from "../../keybinds.ts";
import {
  bypassesKeyEncoder,
  CompositionTracker,
  engineKeyFor,
  focusReport,
  mouseReportCell,
  pointerDragKind,
  sendsHoverMotion,
  wheelButton,
} from "../input/runtime.ts";
import type {
  EngineKey,
  EngineMods,
  EngineMouse,
  ScreenPoint,
  ScreenRange,
} from "../../../../shared/ghostty/engine.ts";
import {
  CopyModeHost,
  copySnapshotJson,
  type CopyHostSession,
  type CopyKey,
  type CopyModeDims,
  type CopySnapshotJson,
} from "../../model/scrollbackMode.ts";

/** The cell grid the host measured for the surface. */
export interface SurfaceMetrics {
  cols: number;
  rows: number;
  cellW: number;
  cellH: number;
}

/** Render-layer metrics handed to the painter (adds device pixel ratio). */
export interface SurfaceRenderMetrics extends SurfaceMetrics {
  dpr: number;
}

/**
 * One observable consequence of a core call, in emission order. The host
 * maps each kind to its platform action; the Rust port emits the same
 * list so differential scenarios compare effect streams directly.
 */
export type SurfaceEffect =
  /** encoded bytes for the pane (`options.onInput`) */
  | { type: "input"; hex: string }
  /** structured AttachMouse report (`options.onMouse`) */
  | {
      type: "mouse_report";
      action: "press" | "motion" | "release" | "moved";
      button?: "left" | "middle" | "right" | null;
      column: number;
      row: number;
      modifiers: number;
    }
  /** structured AttachScroll report (`options.onWheel`) */
  | {
      type: "wheel";
      direction: "up" | "down";
      lines: number;
      column?: number;
      row?: number;
      modifiers: number;
    }
  /**
   * The host should move its authoritative viewport (selection edge
   * auto-scroll, issue #433): emitted once per frame while a select drag
   * holds the pointer in the edge zone. The host decides how — herdr
   * `pane.scroll` for attach panes, local scrollback otherwise.
   */
  | { type: "scroll_request"; direction: "up" | "down"; lines: number }
  /** `options.onSelectionChange` */
  | { type: "selection_change"; text: string | null }
  /**
   * The user *committed* a non-empty local selection — pointer-up after a
   * select drag (incl. reverse drags and edge auto-scroll) or a
   * word/line-widening click (issue #440). Emitted exactly once per commit,
   * right after the matching `selection_change`, and never for drags in
   * progress, scrolls, search-result selections, clears or invalidations.
   * Carries the exact selected text; clipboard side effects are the host's
   * decision (the surface stays DOM-free).
   */
  | { type: "selection_commit"; text: string }
  /**
   * `paste_from_selection` chord (issue #1275): the host resolves its
   * app-global selection clipboard — the slot is host-owned, the core
   * only requests the paste. Consumed even when the slot is empty,
   * like Ghostty's UNAVAILABLE clipboard read.
   */
  | { type: "selection_paste" }
  /**
   * renderer: play a transient selection-overlay response (issue #441).
   * `enter` fires when a select drag's painted range first becomes
   * non-empty (re-fires when a reverse drag re-grows it); `commit` once
   * per committed non-empty selection; `clear` carries the just-cleared
   * range for the fade-out; `cancel` tells the host to drop any playing
   * response because the range's history coordinates lost their
   * identity (resize/reflow/history prune). Selection *geometry* is
   * never delayed — `render_set_selection` still tracks the pointer
   * immediately; this effect only drives paint-side emphasis.
   */
  | {
      type: "render_selection_fx";
      kind: "enter" | "commit" | "clear" | "cancel";
      /** engine-history range; present for `clear` (the just-cleared selection) */
      range?: ScreenRange;
    }
  /** `options.onScroll` — rows above the bottom */
  | { type: "scroll"; rows: number }
  /**
   * The host should move its authoritative viewport to `rows` rows
   * above the bottom — keyboard scroll chords (issue #1255). Like
   * `scroll_request` the host maps it onto `pane.scroll`/
   * `terminal_scroll`; hosts without one fall back to local
   * `scrollTo`.
   */
  | { type: "scroll_viewport_request"; rows: number }
  /** `options.onResize` — the cell grid changed; host tells the pty */
  | { type: "resize"; cols: number; rows: number }
  /** `options.onDead` — the engine trapped or failed */
  | { type: "dead"; message: string }
  /** requestAnimationFrame was requested (host schedules `tick`) */
  | { type: "schedule" }
  /** arm the cursor-blink timer (host owns the timeout) */
  | { type: "blink_arm"; delay_ms: number }
  /** disarm the cursor-blink timer */
  | { type: "blink_disarm" }
  /** renderer: selection highlight range (null clears) */
  | { type: "render_set_selection"; range: ScreenRange | null }
  /** renderer: search-match highlight ranges */
  | { type: "render_set_highlights"; ranges: ScreenRange[] }
  /**
   * renderer/scene: rows the host's authoritative viewport sits above the
   * engine's bottom-anchored `viewportTop` (server-side scroll, issue
   * #436). Selection and highlights stay in engine history coordinates;
   * the scene projects them against `viewportTop - shift`.
   */
  | { type: "render_set_viewport_shift"; shift: number }
  /** renderer: cursor visibility for the current blink phase */
  | { type: "render_set_cursor_visible"; visible: boolean }
  /** vim-style scrollback copy mode entered/exited (issue #1265) —
   *  mirrors `SurfaceEffect::ScrollbackMode` in terminal-surface */
  | { type: "scrollback_mode"; active: boolean }
  /** scrollback-mode yank: canonical selection text the host writes to
   *  the clipboard (issue #1265) */
  | { type: "scrollback_yank"; text: string }
  /** `write_*_file` emit=copy (issue #1276): the screen/scrollback/
   *  selection dump the host writes to the clipboard — an explicit
   *  user copy, ungated like `scrollback_yank` */
  | { type: "write_file"; text: string }
  /** `search_selection` chord (issue #1414): the resolved selection
   *  text the host seeds the find bar with — Ghostty's
   *  `start_search{needle}` apprt action */
  | { type: "search_selection"; text: string }
  /** `end_search` chord (issue #1414): the host closes its find bar —
   *  Ghostty's `end_search` apprt action */
  | { type: "end_search" }
  /** renderer: repaint everything (resize/theme/scroll jump) */
  | { type: "render_invalidate" }
  /** renderer + painter: new cell metrics */
  | { type: "render_set_metrics"; metrics: SurfaceRenderMetrics }
  /** renderer: font change */
  | { type: "render_set_font"; fontFamily?: string; fontSize?: number }
  /** renderer: theme colors */
  | {
      type: "render_set_colors";
      foreground: string;
      background: string;
      cursor: string;
      cursorText?: string | undefined;
    }
  /** renderer: background opacity */
  | { type: "render_set_background_opacity"; alpha: number }
  /** painter: collect dirty rows into the scene */
  | { type: "render_collect" }
  /** painter: emit the frame */
  | { type: "render_frame" }
  /** IME: position the hidden textarea onto the anchor cell (null resets) */
  | {
      type: "ime_anchor";
      rect: { left: number; top: number; width: number; height: number } | null;
    }
  /** IME: show/update the composition overlay text at the anchor */
  | {
      type: "ime_view";
      text: string;
      left: number;
      top: number;
      font: string;
      color: string;
    }
  /** IME: hide the composition overlay and reset the anchor */
  | { type: "ime_view_hide" }
  /** host: move DOM focus to the input (pointerdown always focuses) */
  | { type: "focus" }
  /** host: capture the pointer for this gesture (shell uses the event's pointerId) */
  | { type: "pointer_capture" }
  /** host: the key was consumed — the DOM event's default must be prevented */
  | { type: "prevent_default" };

/** Call result: ordered effects plus an optional return value. */
export interface CoreResult<T = undefined> {
  effects: SurfaceEffect[];
  value: T;
}

const ok = <T>(effects: SurfaceEffect[], value: T): CoreResult<T> => ({ effects, value });
const nofx = <T>(value: T): CoreResult<T> => ({ effects: [], value });

/** Callbacks the core needs from its host options (all optional). */
export interface SurfaceCoreCallbacks {
  onInput?: ((bytes: Uint8Array) => void) | undefined;
  onMouse?:
    | ((event: {
        action: "press" | "motion" | "release" | "moved";
        button?: "left" | "middle" | "right" | null;
        column: number;
        row: number;
        modifiers: number;
      }) => void)
    | undefined;
  onWheel?:
    | ((event: {
        direction: "up" | "down";
        lines: number;
        column?: number;
        row?: number;
        modifiers: number;
      }) => void)
    | undefined;
  /**
   * Paste text for hosts that deliver it through a mode-aware channel
   * (herdr `pane.send_input` wraps `\x1b[200~…\x1b[201~` iff the pane enabled
   * bracketed paste — the TerminalAnsi attach stream carries no mode state,
   * so the local engine always encodes unbracketed, issue #434 / herdr#6215).
   * When set, `paste` hands the raw text here instead of encoded bytes.
   */
  onPasteText?: ((text: string) => void) | undefined;
  onSelectionChange?: ((text: string | null) => void) | undefined;
  onScroll?: ((rowsAboveBottom: number) => void) | undefined;
  onResize?: ((cols: number, rows: number) => void) | undefined;
  onDead?: ((error: unknown) => void) | undefined;
}

/** Everything `measure` needs that the DOM shell probes for it. */
export interface SurfaceMeasureInput {
  /** host element width/height in CSS px */
  hostWidth: number;
  hostHeight: number;
  /** canvas-measured advance of "W" x20 / 20, or 0 when unmeasurable */
  advance: number;
  /** probe-element line height in px, or 0 when unmeasurable */
  probeLineHeight: number;
  /** window.devicePixelRatio || 1 */
  dpr: number;
}

/** Plain-data stand-ins for the DOM events the surface consumes. */
export interface PointerInput {
  button: number;
  shiftKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  clientX: number;
  clientY: number;
}

export interface KeyInput {
  code: string;
  key: string;
  keyCode: number;
  repeat: boolean;
  shiftKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  metaKey: boolean;
  isComposing: boolean;
}

export interface WheelInput {
  deltaX: number;
  deltaY: number;
  shiftKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  clientX: number;
  clientY: number;
}

/** `adjust_selection` operand set (Ghostty Selection.zig:414). */
export type SelectionAdjustDirection =
  | "left"
  | "right"
  | "up"
  | "down"
  | "page_up"
  | "page_down"
  /** `.home` — first live (screen) row, x=0 */
  | "home"
  /** `.end` — last row with text on the screen, end-of-line */
  | "end"
  | "beginning_of_line"
  | "end_of_line";

/** A resolved Ghostty scroll/selection chord — internal to `keyDown`. */
type SurfaceChord =
  | { type: "scroll_page"; up: boolean }
  /** `scroll_to_top` — oldest kept row */
  | { type: "scroll_viewport_top" }
  /** `scroll_to_bottom` — live screen */
  | { type: "scroll_viewport_bottom" }
  /** `scroll_to_selection` — selection-gated */
  | { type: "scroll_to_selection" }
  /** `select_all` */
  | { type: "select_all" }
  /** `adjust_selection` — selection-gated */
  | { type: "adjust_selection"; direction: SelectionAdjustDirection }
  /** `paste_from_selection` — host resolves the selection clipboard */
  | { type: "paste_selection" }
  /** `write_screen_file` / `write_scrollback_file` /
   *  `write_selection_file` — emit=copy only (issue #1276) */
  | { type: "write_file"; loc: "screen" | "scrollback" | "selection" }
  /** `search_selection` — selection-gated (issue #1414) */
  | { type: "search_selection" }
  /** `navigate_search` — search-active-gated (issue #1414) */
  | { type: "navigate_search"; toward: "older" | "newer" }
  /** `end_search` — search-active-gated (issue #1414) */
  | { type: "end_search" };

/** pixel rect of the surface root, for client→cell conversion */
export interface SurfaceRect {
  left: number;
  top: number;
}

const WHEEL_PIXELS_PER_LINE = 40;
const BLINK_DELAY_MS = 530;
const DOUBLE_CLICK_MS = 500;
/**
 * Frames of unchanged viewport-scroll state before a deferred selection
 * commit lands (issue #639): a select drag that coincided with host scroll
 * keeps its moving end tracking until in-flight `pane.scroll` flushes
 * report back through `hostScrollChanged`; the commit fires once the
 * version has been quiet this many ticks, or at the hard cap.
 */
const COMMIT_SETTLE_QUIET_TICKS = 12;
/** attach frames that must pass without an offset-changing scroll
 *  report before the selection cache trusts engine rows again
 *  (issue #1636 audit) */
const SCROLL_QUIET_WRITES = 2;
/** ticks a content-unverified scroll report may stay pending before the
 *  bounded fallback adopts the reported metrics (issue #1636 audit) */
const SCROLL_PENDING_MAX_TICKS = 90;
/** ticks a drift suppression may hold with no scroll report in flight
 *  before the surface re-anchors on the content actually present */
const SCROLL_SUPPRESS_MAX_TICKS = 60;
/** ticks a drift suppression must hold before cache revalidation may
 *  count identity-break strikes — the scroll-report poll (~100ms)
 *  delivers the matching report well inside this bound, so earlier
 *  mismatches are in-flight frames, not identity breaks */
const SCROLL_STRIKE_MIN_TICKS = 15;
/** hard cap so continuous host scrolling cannot hold a commit forever */
const COMMIT_SETTLE_MAX_TICKS = 300;

function hex(bytes: Uint8Array): string {
  return [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
}

function ordered(a: ScreenPoint, b: ScreenPoint): ScreenRange {
  return a.y < b.y || (a.y === b.y && a.x <= b.x)
    ? { start: a, end: b }
    : { start: b, end: a };
}

function rangeEmpty(range: ScreenRange): boolean {
  return range.start.x === range.end.x && range.start.y === range.end.y;
}

/**
 * The surface's whole non-DOM state machine. One instance per pane;
 * `surface.ts` (and later the GPUI view / Rust port) drives it with
 * plain inputs and executes the returned effects.
 */
export class SurfaceCore {
  private readonly session: GhosttySession;
  private readonly callbacks: SurfaceCoreCallbacks;
  private colors: GhosttyThemeColors;
  private fontFamily: string;
  private fontSize: number;
  private lineHeight: number | undefined;
  readOnly: boolean;

  private metrics: SurfaceMetrics | null = null;
  private scrollOffset = 0;
  private selection: ScreenRange | null = null;
  /**
   * The selection's moving end (Ghostty `Selection.end`) — `selection`
   * is stored ordered, so the head is tracked separately for keyboard
   * `adjust_selection` (issue #1255).
   */
  private selectionHead: ScreenPoint | null = null;
  private drag: {
    kind: "select" | "mouse";
    anchor: ScreenPoint;
    moved: boolean;
    button?: "left" | "middle" | "right";
    reported?: boolean;
    /** pointer position in cell units relative to the surface origin; may
     *  leave the grid while auto-scrolling (issue #433) */
    pointer?: { col: number; row: number };
    /** edge auto-scroll state while a select drag holds the pointer at a
     *  viewport edge */
    edge?: { direction: "up" | "down"; lines: number } | null;
    /** a `scroll_request` was emitted during this drag (issue #639) */
    scrolled: boolean;
    /** `viewportVersion` at pointer-down — detects scroll mid-gesture */
    downVersion: number;
    /**
     * Post-release settle (issue #639): set on pointer-up when the drag
     * coincided with viewport activity; the moving end keeps tracking and
     * the commit is deferred until the scroll flush goes quiet.
     */
    settle?: { quiet: number; ticks: number; lastVersion: number } | null;
  } | null = null;
  private readonly composition = new CompositionTracker();
  private imeAnchor: ScreenPoint | null = null;
  private lastCursor: ScreenPoint | null = null;
  private hoverPoint: { point: ScreenPoint; mods: EngineMods } | null = null;
  private lastHoverSent: ScreenPoint | null = null;
  private pendingDragMotion: {
    button: "left" | "middle" | "right";
    point: ScreenPoint;
    mods: number;
  } | null = null;
  private paneMouseCapture: boolean | null = null;
  private pressed = new Set<string>();
  private lastClick = { at: 0, count: 0 };
  private cursorPhase = true;
  /** copy mode owns the cursor cell — the live engine cursor stays hidden
   *  until the host releases the overlay (issue #1265) */
  private cursorSuppressed = false;
  /** vim-style scrollback copy mode state + tracked-row anchors
   *  (issue #1265) — the shared `CopyModeHost` contract, mirrored by
   *  `scrollback_mode::ScrollbackMode` in terminal-surface */
  private readonly scrollback = new CopyModeHost();
  /**
   * The host's authoritative viewport offset (herdr `pane.scroll_changed`,
   * issue #436/#1636): selection and highlight coordinates are stored in
   * *logical* kept-row space — `logicalViewportTop() + viewport row` —
   * where the logical space indexes the host's retained scrollback plus
   * screen (`max + viewportRows` rows). Logical rows are invariant under
   * scroll and append; only a shrinking `max` (history prune) or a
   * `viewportRows` change (reflow) invalidates them. `shift` is the value
   * handed to the renderer (`render_set_viewport_shift`): the scene
   * projects `history().viewportTop - shift`, which must equal the
   * logical top row `max - offset` while the engine's own `viewportTop`
   * stays 0 on the viewport-snapshot attach stream.
   */
  private hostScroll: {
    offset: number;
    max: number;
    viewportRows: number;
    shift: number;
  } | null = null;
  /**
   * The *content-confirmed* scroll metrics (issue #1636 audit):
   * `host_scroll` above is the raw `pane.scroll_changed` report and
   * feeds only the scrollbar, scroll requests and invalidation.
   * `frameScroll` is the set display projection, pointer hit-testing
   * and copy resolution actually use — it moves only when engine
   * content proves the candidate window via accumulated logical-row
   * `text_of` probes, so no paint ever pairs new characters with a
   * stale projection. Reports whose matching frame has not landed sit
   * in `pendingScroll`; while the binding is unverified
   * `scrollSuppressed` hides the selection/highlight projections
   * (the stored logical ranges are untouched and restore verbatim).
   */
  private frameScroll: {
    offset: number;
    max: number;
    viewportRows: number;
    shift: number;
  } | null = null;
  private pendingScroll: {
    offset: number;
    max: number;
    viewportRows: number;
    shift: number;
  } | null = null;
  private pendingQuietWrites = 0;
  private pendingTicks = 0;
  private scrollSuppressed = false;
  private suppressedTicks = 0;
  /**
   * Logical-row text anchors for scroll-binding verification
   * (issue #1636 audit): full-row `textOf` captured for viewport rows
   * while the frame binding was confirmed. Scrollback probes
   * (`y < max`) are immutable once written, so a contradiction is hard
   * evidence of drift or a wrong candidate window.
   */
  private readonly scrollProbes = new Map<
    number,
    { text: string; scrollback: boolean }
  >();
  /**
   * Selected logical rows' slice text (issue #1636): the attach stream
   * delivers viewport snapshots, so engine rows are rewritten on every
   * host scroll and `textOf` cannot reach rows outside the viewport.
   * While a selection covers a row that is still displayed, its covered
   * slice text and wrap flag are captured here; copy/`selection_change`
   * then assembles the canonical `textOf`-equivalent string from the
   * cache plus live reads. Entries are re-validated on every
   * `hostScrollChanged` so a frame processed under stale scroll metrics
   * cannot leave wrong text behind.
   */
  private readonly selectionCache = new Map<
    number,
    Map<
      string,
      { text: string; continues: boolean | null; strikes: number }
    >
  >();
  private highlightRanges: ScreenRange[] = [];
  /** Ghostty `self.search != null` analogue (issue #1414): a non-empty
   *  `search()` arms it, `search("")`/`end_search` clears it — gates
   *  `navigate_search`/`end_search` fall-through like `performable` */
  private searchActive = false;
  /**
   * Monotonic counter bumped by every viewport-affecting update —
   * `hostScrollChanged` and local `scrollTo` changes (issue #639). The
   * commit settle compares it across ticks to detect an in-flight scroll
   * flush; it carries no ordering meaning beyond "changed".
   */
  private viewportVersion = 0;
  /**
   * Consecutive attach writes since the last offset-changing scroll
   * report (issue #1636 audit). `pane.scroll_changed` has no ordering
   * vs the frame stream, so a write arriving right after a report may
   * still carry pre-scroll content; cache maintenance (revalidate +
   * capture) only runs once metrics have been quiet across
   * `SCROLL_QUIET_WRITES` frames, bounding how stale a frame can be
   * when engine rows are read for the cache. Append-only reports
   * (`max` grows, `offset` unchanged) do not reset it — they preserve
   * the logical row mapping.
   */
  private scrollQuietWrites = 0;
  private disposed = false;
  private dead = false;
  private readonly isMac: boolean;
  private deadMessage: string | null = null;

  constructor(
    session: GhosttySession,
    options: {
      colors: GhosttyThemeColors;
      fontFamily: string;
      fontSize: number;
      lineHeight?: number | undefined;
      readOnly?: boolean | undefined;
      /**
       * Host OS is macOS — selects the Ghostty `super` chord table over
       * the ctrl/shift table (issue #1255). The Electron host passes
       * `isMacPlatform()`; the wasm target's own platform is irrelevant.
       */
      isMac?: boolean | undefined;
    } & SurfaceCoreCallbacks,
  ) {
    this.session = session;
    this.colors = options.colors;
    this.fontFamily = options.fontFamily;
    this.fontSize = options.fontSize;
    this.lineHeight = options.lineHeight;
    this.readOnly = options.readOnly ?? false;
    this.isMac = options.isMac ?? false;
    this.callbacks = {
      onInput: options.onInput,
      onMouse: options.onMouse,
      onWheel: options.onWheel,
      onSelectionChange: options.onSelectionChange,
      onScroll: options.onScroll,
      onResize: options.onResize,
      onDead: options.onDead,
    };
    try {
      this.session.setColors(engineColors(this.colors));
    } catch (error) {
      this.fail(error, []);
    }
  }

  get isDisposed(): boolean {
    return this.disposed;
  }

  get isDead(): boolean {
    return this.dead;
  }

  get deadError(): string | null {
    return this.deadMessage;
  }

  /** an IME composition is in flight (compositionstart..compositionend) */
  get compositionActive(): boolean {
    return this.composition.active;
  }

  get selectionRange(): ScreenRange | null {
    return this.selection;
  }

  /** the selection as painted — null while it covers a single point */
  private paintedSelection(): ScreenRange | null {
    return this.selection !== null && !rangeEmpty(this.selection)
      ? this.selection
      : null;
  }

  // ---- shared helpers -------------------------------------------------------

  private static modsOf(event: {
    shiftKey: boolean;
    altKey: boolean;
    ctrlKey: boolean;
  }): number {
    return (event.shiftKey ? 1 : 0) | (event.altKey ? 2 : 0) | (event.ctrlKey ? 4 : 0);
  }

  /** screen point -> pane-grid attach cell (viewport coords + clamps) */
  private attachCell(
    point: ScreenPoint,
    effects: SurfaceEffect[],
  ): { column: number; row: number } | null {
    // an unverified binding cannot say which pane row a cell is —
    // reporting one would feed the host app a wrong position
    if (this.scrollSuppressed) return null;
    if (!this.metrics) return null;
    const top = this.effectiveViewportTop(effects);
    if (top === undefined) return null;
    const cell = mouseReportCell(point, top, this.metrics.cols, this.metrics.rows);
    return cell ? { column: cell.col, row: cell.row } : null;
  }

  /** logical kept-row y of the first displayed row — the coordinate
   *  space selection/highlights live in (issue #1636): the
   *  *frame-confirmed* `max - offset` while a host viewport is known,
   *  else the engine's own `viewportTop` (local kept history). The
   *  confirmed set — never the raw report — is what the painted chars
   *  actually correspond to, so projection, pointer and copy always
   *  agree with the screen at every intermediate paint (issue #1636
   *  audit). */
  private effectiveViewportTop(effects: SurfaceEffect[]): number | undefined {
    if (this.frameScroll) {
      return Math.max(0, this.frameScroll.max - this.frameScroll.offset);
    }
    const top = this.trySession(effects, () => this.session.history().viewportTop);
    return top;
  }

  /** engine kept-row y for a logical row — identity without a host
   *  viewport (logical == engine kept rows); on the snapshot attach
   *  stream only rows inside the reported viewport resolve, the
   *  rest live solely in host scrollback. The engine index is kept-row
   *  space: `history().viewportTop + viewport row`, which is the row
   *  itself on a scrollback-less snapshot engine and the scrollback
   *  offset on a local-history one. */
  private engineRowForLogical(y: number, effects: SurfaceEffect[]): number | null {
    const hs = this.frameScroll;
    if (!hs) return y;
    const rel = y - (hs.max - hs.offset);
    if (rel < 0 || rel >= hs.viewportRows) return null;
    const history = this.trySession(effects, () => this.session.history());
    if (history === undefined) return null;
    const engineY = history.viewportTop + rel;
    return engineY >= 0 && engineY < history.total ? engineY : null;
  }

  /** logical kept-row y for an engine kept-row y (inverse of
   *  `engineRowForLogical`; identity without a host viewport) */
  private logicalRowForEngine(y: number, effects: SurfaceEffect[]): number {
    const hs = this.frameScroll;
    if (!hs) return y;
    const history = this.trySession(effects, () => this.session.history());
    if (history === undefined) return hs.max - hs.offset + y;
    return hs.max - hs.offset + (y - history.viewportTop);
  }

  private sendStructuredMouse(
    action: "press" | "motion" | "release" | "moved",
    button: "left" | "middle" | "right" | null,
    point: ScreenPoint,
    modifiers: number,
    effects: SurfaceEffect[],
  ): void {
    const cell = this.attachCell(point, effects);
    if (!cell) return;
    if (this.callbacks.onMouse) {
      effects.push({
        type: "mouse_report",
        action,
        button,
        column: cell.column,
        row: cell.row,
        modifiers,
      });
      return;
    }
    // engine-encoded fallback: the encoder has no "moved" action and no
    // buttonless press/release — those only exist as structured reports
    if (action === "moved" || button === null) return;
    this.sendMouse(action, button, point, modifiers, effects);
  }

  private emit(bytes: Uint8Array, effects: SurfaceEffect[]): void {
    if (bytes.length === 0 || this.readOnly) return;
    effects.push({ type: "input", hex: hex(bytes) });
  }

  private fail(error: unknown, effects: SurfaceEffect[]): void {
    if (this.dead) return;
    this.dead = true;
    this.deadMessage = error instanceof Error ? error.message : String(error);
    effects.push({ type: "dead", message: this.deadMessage });
  }

  /** session call wrapper: run fn, convert throws into a dead effect */
  private trySession<T>(
    effects: SurfaceEffect[],
    fn: () => T,
  ): T | undefined {
    try {
      return fn();
    } catch (error) {
      this.fail(error, effects);
      return undefined;
    }
  }

  private schedule(effects: SurfaceEffect[]): void {
    if (this.disposed) return;
    effects.push({ type: "schedule" });
  }

  // ---- public surface (mirrors GhosttySurface) -------------------------------

  /** attach bytes exactly as they arrived */
  write(data: string | Uint8Array): CoreResult {
    const effects: SurfaceEffect[] = [];
    try {
      this.session.write(data);
    } catch (error) {
      this.fail(error, effects);
      return ok(effects, undefined);
    }
    // resolve the scroll binding against the frame that just landed,
    // then — once metrics have been quiet across `SCROLL_QUIET_WRITES`
    // frames and no candidate is in flight — maintain the selection
    // cache and refresh content anchors (issue #1636 audit). Live
    // screen rows also change every frame, so displayed rows are
    // re-captured on the same gate.
    if (this.hostScroll) {
      this.scrollQuietWrites += 1;
      this.advanceScrollBinding(effects);
      // cache revalidation also runs under a *settled* drift
      // suppression: a scrollback-cap prune shifts row identity
      // without any report, and the strikes are the only detector —
      // but only once the report poll window has passed, since earlier
      // mismatches can still be in-flight scroll frames.
      // `cacheSelectionRows`/`captureScrollProbes` keep their own
      // suppression gates.
      if (
        this.scrollQuietWrites >= SCROLL_QUIET_WRITES &&
        !this.pendingScroll &&
        (!this.scrollSuppressed ||
          this.suppressedTicks >= SCROLL_STRIKE_MIN_TICKS)
      ) {
        this.revalidateSelectionCache(effects);
        if (this.selection) this.cacheSelectionRows(this.selection, effects);
        this.captureScrollProbes(effects);
      }
    }
    this.schedule(effects);
    return ok(effects, undefined);
  }

  getSelectionText(): CoreResult<string> {
    const effects: SurfaceEffect[] = [];
    if (!this.selection) return ok(effects, "");
    const text = this.selectionText(this.selection, effects);
    return ok(effects, text);
  }

  clearSelection(): CoreResult {
    const effects: SurfaceEffect[] = [];
    if (!this.selection) return ok(effects, undefined);
    const cleared = this.paintedSelection();
    this.selection = null;
    this.selectionHead = null;
    effects.push({ type: "render_set_selection", range: null });
    effects.push({ type: "selection_change", text: null });
    // the fade-out is only offered when the cleared range's history
    // coordinates still identify the same content (issue #441)
    if (cleared) {
      effects.push({ type: "render_selection_fx", kind: "clear", range: cleared });
    }
    this.schedule(effects);
    return ok(effects, undefined);
  }

  /** scroll the kept history: positive rows move the viewport up, 0 returns to the newest rows */
  scrollTo(rowsAboveBottom: number): CoreResult {
    const effects: SurfaceEffect[] = [];
    const max = this.session.history().scrollback;
    const next = Math.max(0, Math.min(rowsAboveBottom, max));
    if (next === this.scrollOffset) return ok(effects, undefined);
    this.scrollOffset = next;
    this.viewportVersion += 1;
    const scrolled = this.trySession(effects, () => {
      this.session.scrollFromBottom(next);
    });
    if (scrolled === undefined && this.dead) return ok(effects, undefined);
    effects.push({ type: "render_invalidate" });
    effects.push({ type: "scroll", rows: next });
    this.schedule(effects);
    return ok(effects, undefined);
  }

  /** hide/show the live engine cursor while a host overlay owns the
   *  cursor cell (copy mode); the next tick re-asserts the flag */
  setCursorSuppressed(suppressed: boolean): CoreResult {
    const effects: SurfaceEffect[] = [];
    if (this.cursorSuppressed === suppressed) return ok(effects, undefined);
    this.cursorSuppressed = suppressed;
    if (suppressed) effects.push({ type: "render_set_cursor_visible", visible: false });
    this.schedule(effects);
    return ok(effects, undefined);
  }

  scrollBy(lines: number): CoreResult {
    return this.scrollTo(this.scrollOffset + lines);
  }

  scrollToBottom(): CoreResult {
    return this.scrollTo(0);
  }

  // ---- scrollback copy mode (issue #1265) ---------------------------------
  // Mirrors `SurfaceCore`'s scrollback section in crates/terminal-surface:
  // the shared `CopyModeHost` owns mode state + tracked-row anchors; this
  // layer maps its events onto scroll/repaint/yank effects.

  private copyDims(): CopyModeDims | null {
    const m = this.metrics;
    return m ? { cols: m.cols, rows: m.rows } : null;
  }

  private copySession(): CopyHostSession {
    const s = this.session;
    return {
      history: () => s.history(),
      cursorState: () => s.cursorState(),
      modes: () => s.modes(),
      textRows: (a, b) => s.textRows(a, b),
      textOf: (r) => s.textOf(r),
      trackRow: (y) => s.trackRow(y),
      trackedRowY: (h) => s.trackedRowY(h),
      setTrackedRow: (h, y) => s.setTrackedRow(h, y),
      freeTrackedRow: (h) => s.freeTrackedRow(h),
    };
  }

  /** Whether the surface is currently in scrollback copy mode — hosts
   *  route every key to {@link scrollbackKey} while true. */
  scrollbackActive(): boolean {
    return this.scrollback.isActive();
  }

  /** Enter copy mode (herdr `enter_copy_mode`). Requires `measure` to
   *  have run — the cursor/viewport anchor needs real cell dims. */
  enterScrollbackMode(): CoreResult {
    const effects: SurfaceEffect[] = [];
    const dims = this.copyDims();
    if (!dims) return ok(effects, undefined);
    try {
      this.scrollback.enter(this.copySession(), dims);
    } catch (error) {
      this.fail(error, effects);
      return ok(effects, undefined);
    }
    effects.push({ type: "scrollback_mode", active: true });
    // herdr enter_copy_mode drops any live text selection — the copy
    // selection is the only selection in mode.
    if (this.selection) {
      this.selection = null;
      this.selectionHead = null;
      effects.push({ type: "render_set_selection", range: null });
      effects.push({ type: "selection_change", text: null });
    }
    this.schedule(effects);
    return ok(effects, undefined);
  }

  /** Route one copy-mode key. The caller has already confirmed
   *  {@link scrollbackActive}; every key is swallowed by the model
   *  (herdr modal contract). `key` uses the shared `CopyKey`
   *  vocabulary. */
  scrollbackKey(key: CopyKey): CoreResult {
    const effects: SurfaceEffect[] = [];
    const dims = this.copyDims();
    if (!dims) return ok(effects, undefined);
    let events;
    try {
      events = this.scrollback.key(this.copySession(), dims, key);
    } catch (error) {
      this.fail(error, effects);
      return ok(effects, undefined);
    }
    for (const ev of events) {
      if (ev.type === "scroll") {
        effects.push(...this.scrollTo(ev.rowsAboveBottom).effects);
      } else if (ev.type === "repaint") {
        effects.push({ type: "render_invalidate" });
      } else {
        effects.push({ type: "scrollback_mode", active: false });
        if (ev.yank) {
          const text = this.trySession(effects, () => this.copySession().textOf(ev.yank!));
          if (text) effects.push({ type: "scrollback_yank", text });
        }
      }
    }
    this.schedule(effects);
    return ok(effects, undefined);
  }

  /** Leave scrollback copy mode without yanking — the plain `q` path:
   *  restores `entryOffsetFromBottom` and emits `scrollback_mode
   *  { active: false }`. Hosts use this for the single-owner handoff
   *  (entering on another pane exits this one first, herdr
   *  `enter_copy_mode` contract). */
  exitScrollbackMode(): CoreResult {
    if (!this.scrollback.isActive()) return ok([], undefined);
    return this.scrollbackKey({ kind: "char", ch: "q" });
  }

  /** Per-frame reconcile for non-key updates (attach output, wheel,
   *  resize): resolves tracked row pins into deterministic remaps,
   *  drops components whose rows were discarded, and re-syncs the
   *  viewport offset. Returns effects only when visible state moved. */
  scrollbackFrame(): CoreResult {
    const effects: SurfaceEffect[] = [];
    const dims = this.copyDims();
    if (!dims) return ok(effects, undefined);
    let changed: boolean;
    try {
      changed = this.scrollback.frame(this.copySession(), dims);
    } catch (error) {
      this.fail(error, effects);
      return ok(effects, undefined);
    }
    if (changed) {
      effects.push({ type: "render_invalidate" });
      this.schedule(effects);
    }
    return ok(effects, undefined);
  }

  /** Overlay data for the current frame — `null` when inactive. Rows
   *  are absolute kept rows; the renderer maps them through the engine
   *  viewport exactly like selection/search washes. */
  scrollbackSnapshot(): CopySnapshotJson | null {
    const dims = this.copyDims();
    if (!dims) return null;
    try {
      const view = this.scrollback.snapshot(this.copySession(), dims);
      return view ? copySnapshotJson(view) : null;
    } catch {
      return null;
    }
  }

  // ---- keyboard scroll / selection (issue #1255) ------------------------
  //
  // Ghostty's default binds give the keyboard a complete scroll and
  // selection surface (`super+page_*`, `super+home/end`, `super+j`,
  // `super+a`, `shift+arrow/page/home/end` → `adjust_selection`). These
  // methods are the surface half: scroll requests emit
  // `scroll_viewport_request` so the host moves the *authoritative*
  // viewport (`pane.scroll`, the same path edge auto-scroll takes)
  // instead of the engine-local `scrollTo` fallback — an observe pane
  // must never scroll its local engine. Selection operations mutate
  // the local selection state exactly like pointer drags do.

  /** rows above the bottom the viewport currently shows — the host's
   *  authoritative offset when known (observe mode), else the local
   *  engine scroll offset */
  private currentOffset(): number {
    return this.hostScroll?.offset ?? this.scrollOffset;
  }

  /** the largest rows-above-bottom offset the viewport can reach */
  private maxOffset(effects: SurfaceEffect[]): number | undefined {
    if (this.hostScroll) return this.hostScroll.max;
    const history = this.trySession(effects, () => this.session.history());
    return history === undefined ? undefined : history.scrollback;
  }

  /** viewport rows — host-reported when known, else the measured grid */
  private viewportRows(): number {
    return this.hostScroll?.viewportRows ?? this.metrics?.rows ?? 24;
  }

  /** emit a `scroll_viewport_request` when `rows` differs from the
   *  current authoritative offset */
  private requestScrollViewport(rows: number, effects: SurfaceEffect[]): void {
    const clamped = Math.max(0, rows);
    if (clamped === this.currentOffset()) return;
    effects.push({ type: "scroll_viewport_request", rows: clamped });
    this.schedule(effects);
  }

  /** Ghostty `scroll_page_up`/`scroll_page_down`: one viewport of
   *  history per press, clamped at both ends. */
  scrollPage(up: boolean): CoreResult {
    const effects: SurfaceEffect[] = [];
    const max = this.maxOffset(effects);
    if (max === undefined) return ok(effects, undefined);
    const page = this.viewportRows();
    const cur = this.currentOffset();
    const target = up ? Math.min(cur + page, max) : Math.max(cur - page, 0);
    this.requestScrollViewport(target, effects);
    return ok(effects, undefined);
  }

  /** Ghostty `scroll_to_top`: jump to the oldest kept row. */
  scrollViewportTop(): CoreResult {
    const effects: SurfaceEffect[] = [];
    const max = this.maxOffset(effects);
    if (max !== undefined) this.requestScrollViewport(max, effects);
    return ok(effects, undefined);
  }

  /** Ghostty `scroll_to_bottom`: return to the live screen. */
  scrollViewportBottom(): CoreResult {
    const effects: SurfaceEffect[] = [];
    this.requestScrollViewport(0, effects);
    return ok(effects, undefined);
  }

  /** Ghostty `scroll_to_selection`: bring the selection's moving end
   *  into the viewport — top-aligned when it sits above, bottom-aligned
   *  when below (Surface.zig:5786-5802). Returns `false` when there is
   *  no selection so the host can let the key fall through like
   *  Ghostty's `return false`. */
  scrollToSelection(): CoreResult<boolean> {
    const effects: SurfaceEffect[] = [];
    const head = this.selectionHead ?? this.selection?.end ?? null;
    if (head === null) return ok(effects, false);
    const target = this.scrollTargetForPoint(head.y, effects);
    if (target !== null) this.requestScrollViewport(target, effects);
    return ok(effects, true);
  }

  /** rows-above-bottom offset that puts logical row `y` inside the
   *  viewport: top-align when above, bottom-align when below, `null`
   *  when already visible */
  private scrollTargetForPoint(y: number, effects: SurfaceEffect[]): number | null {
    const top = this.effectiveViewportTop(effects);
    if (top === undefined) return null;
    const rows = this.viewportRows();
    const max = this.maxOffset(effects);
    if (max === undefined) return null;
    if (this.scrollSuppressed) return null;
    if (this.frameScroll) {
      // logical space: viewport covers [max - offset, max - offset + rows);
      // solving for the offset that top/bottom-aligns `y` gives
      // offset = max - vlt' with vlt' = y or y - rows + 1
      const target =
        y < top ? max - y : y > top + rows - 1 ? max - (y - rows + 1) : null;
      return target === null ? null : Math.min(Math.max(0, target), max);
    }
    const history = this.trySession(effects, () => this.session.history());
    if (history === undefined) return null;
    const scrollback = history.scrollback;
    const target =
      y < top ? scrollback - y : y > top + rows - 1 ? scrollback - (y - rows + 1) : null;
    return target === null ? null : Math.min(Math.max(0, target), max);
  }

  /** Ghostty `select_all` (`screens.active.selectAll`): the whole kept
   *  history — scrollback plus the live screen. On the snapshot attach
   *  stream the engine only holds the viewport, so the selectable range
   *  is the displayed logical rows (host scrollback text is unreachable
   *  — issue #1636). */
  selectAll(): CoreResult {
    const effects: SurfaceEffect[] = [];
    const m = this.metrics;
    if (!m) return ok(effects, undefined);
    // an unverified binding cannot say which logical rows the viewport
    // covers — selecting now would anchor the range to rows the next
    // bind moves away from (issue #1636 audit)
    if (this.scrollSuppressed) return ok(effects, undefined);
    let range: ScreenRange;
    if (this.frameScroll) {
      const top = this.effectiveViewportTop(effects);
      const vr = this.frameScroll.viewportRows;
      if (top === undefined) return ok(effects, undefined);
      range = {
        start: { x: 0, y: top },
        end: { x: m.cols - 1, y: top + vr - 1 },
      };
    } else {
      const history = this.trySession(effects, () => this.session.history());
      if (history === undefined || history.total === 0) return ok(effects, undefined);
      range = {
        start: { x: 0, y: 0 },
        end: { x: m.cols - 1, y: Math.min(history.total - 1, 0xffffffff) },
      };
    }
    this.selection = range;
    this.selectionHead = range.end;
    effects.push({ type: "render_set_selection", range });
    const text = this.selectionText(range, effects);
    effects.push({ type: "selection_change", text: text || null });
    this.schedule(effects);
    return ok(effects, undefined);
  }

  /** `write_screen_file`/`write_scrollback_file`/`write_selection_file`
   *  emit=copy (issue #1276): resolve the dump's kept-row range and hand
   *  the canonical `text_of` text to the host as a `write_file` effect.
   *  Kept-row coordinates match `selectAll`: scrollback rows precede the
   *  screen rows, so the screen occupies `[scrollback, total)` and the
   *  scrollback dump `[0, scrollback)`. An empty dump or a missing
   *  selection emits nothing — like Ghostty's UNAVAILABLE read, the
   *  chord stays consumed. */
  private writeFileDump(
    loc: "screen" | "scrollback" | "selection",
    effects: SurfaceEffect[],
  ): void {
    if (loc === "selection") {
      const sel = this.selection;
      if (!sel) return;
      const text = this.selectionText(sel, effects);
      if (text) effects.push({ type: "write_file", text });
      return;
    }
    const m = this.metrics;
    if (!m) return;
    const history = this.trySession(effects, () => this.session.history());
    if (history === undefined) return;
    const startY = loc === "scrollback" ? 0 : history.scrollback;
    const endY = loc === "scrollback" ? history.scrollback : history.total;
    if (endY <= startY) return;
    const range: ScreenRange = {
      start: { x: 0, y: startY },
      end: { x: m.cols - 1, y: Math.min(endY - 1, 0xffffffff) },
    };
    const text = this.trySession(effects, () => this.session.textOf(range));
    if (text) effects.push({ type: "write_file", text });
  }

  /** `adjust_selection` directions (Selection.zig:380-492). The moving
   *  end (`selectionHead`) advances; the other endpoint stays anchored.
   *  Returns `false` — host falls through to the pane — when there is
   *  no selection, matching Ghostty's early `return false`. Cell-exact
   *  text skipping (ghostty's `cellIterator` walks to the next *text*
   *  cell) is approximated geometrically; blank-cell skipping only
   *  applies to the vertical `Down`/`End` scans below. */
  adjustSelection(direction: SelectionAdjustDirection): CoreResult<boolean> {
    const effects: SurfaceEffect[] = [];
    const range = this.selection;
    const m = this.metrics;
    if (!range || !m) return ok(effects, false);
    const cols = m.cols;
    // logical kept-row space: without a host viewport it is the engine's
    // kept rows; with one it is `max + viewportRows` rows whose screen
    // page starts at logical `max` (issue #1636)
    let total: number;
    let scrollback: number;
    let maxY: number;
    if (this.hostScroll) {
      const hs = this.hostScroll;
      total = Math.max(1, hs.max + hs.viewportRows);
      scrollback = hs.max;
      maxY = total - 1;
    } else {
      const history = this.trySession(effects, () => this.session.history());
      if (history === undefined) return ok(effects, false);
      total = Math.max(1, history.total);
      scrollback = history.scrollback;
      maxY = Math.min(total - 1, 0xffffffff);
    }

    const head = this.selectionHead ?? range.end;
    const anchor =
      head.x === range.start.x && head.y === range.start.y ? range.end : range.start;
    const vpRows = Math.max(1, this.viewportRows());

    let next: ScreenPoint = { ...head };
    switch (direction) {
      case "left":
        if (next.x > 0) next.x -= 1;
        else if (next.y > 0) {
          next.y -= 1;
          next.x = cols - 1;
        }
        break;
      case "right":
        if (next.x + 1 < cols) next.x += 1;
        else if (next.y < total - 1) {
          next.y += 1;
          next.x = 0;
        }
        break;
      case "up":
        if (next.y > 0) next.y -= 1;
        else next.x = 0;
        break;
      case "down": {
        // ghostty walks to the next row containing text; at the
        // bottom it falls back to end-of-line
        let y = next.y;
        let found = false;
        while (y + 1 < total) {
          y += 1;
          if (this.rowHasText(y, cols, effects)) {
            found = true;
            break;
          }
        }
        if (found) next.y = y;
        else next.x = cols - 1;
        break;
      }
      case "page_up":
        if (next.y >= vpRows) next.y -= vpRows;
        else next = { x: 0, y: Math.max(0, scrollback) };
        break;
      case "page_down":
        if (next.y + vpRows >= total) {
          // ghostty `.end`: last row with text inside the screen
          next = this.lastTextPoint(maxY, scrollback, cols, effects);
        } else {
          next.y += vpRows;
        }
        break;
      case "home":
        // `.home` pins the *screen* page's top-left — the first
        // live row, not the oldest scrollback row
        next = { x: 0, y: Math.min(Math.max(0, scrollback), maxY) };
        break;
      case "end":
        next = this.lastTextPoint(maxY, scrollback, cols, effects);
        break;
      case "beginning_of_line":
        next.x = 0;
        break;
      case "end_of_line":
        next.x = cols - 1;
        break;
    }
    next.x = Math.min(next.x, cols - 1);
    next.y = Math.min(next.y, maxY);

    const newRange = ordered(anchor, next);
    this.selection = newRange;
    this.selectionHead = next;
    const empty = rangeEmpty(newRange);
    effects.push({ type: "render_set_selection", range: empty ? null : newRange });
    const text = this.selectionText(newRange, effects);
    effects.push({ type: "selection_change", text: text || null });
    // ghostty scrolls the endpoint into view after every adjust
    const target = this.scrollTargetForPoint(next.y, effects);
    if (target !== null) this.requestScrollViewport(target, effects);
    this.schedule(effects);
    return ok(effects, true);
  }

  /** whether logical row `y` contains any text — the scan primitive
   *  behind `down`'s blank-row skip and `end`'s last-text search. On
   *  the snapshot attach stream rows outside the viewport cannot be
   *  read, so they count as text (the scan stops rather than skipping
   *  content it cannot see, issue #1636). */
  private rowHasText(y: number, cols: number, effects: SurfaceEffect[]): boolean {
    // an unverified binding cannot prove which row this is — count it
    // as text so the scan stops rather than skipping content it
    // cannot see (issue #1636 audit)
    if (this.scrollSuppressed) return true;
    const engineY = this.engineRowForLogical(y, effects);
    if (engineY === null) return true;
    const range: ScreenRange = {
      start: { x: 0, y: engineY },
      end: { x: cols - 1, y: engineY },
    };
    const text = this.trySession(effects, () => this.session.textOf(range));
    return text !== undefined && text.trim() !== "";
  }

  /** ghostty `.end`: scan upward from the bottom of the screen for the
   *  last row holding text; falls back to the bottom-right cell */
  private lastTextPoint(
    maxY: number,
    scrollback: number,
    cols: number,
    effects: SurfaceEffect[],
  ): ScreenPoint {
    const screenTop = Math.min(Math.max(0, scrollback), maxY);
    let y = maxY;
    for (;;) {
      if (y < screenTop || this.rowHasText(y, cols, effects)) break;
      if (y === screenTop) break;
      y -= 1;
    }
    return { x: cols - 1, y };
  }

  /**
   * The host's authoritative scroll offset moved (herdr
   * `pane.scroll_changed`, issues #436/#1636). Selection, highlights and
   * pointer cells live in logical kept-row space — invariant under scroll
   * and append — so the only work here is re-projecting the renderer
   * (`shift = offset - max`, making `viewportTop - shift` equal the
   * logical top `max - offset`) and re-validating cached selection text
   * against the freshest metrics. A `viewportRows` change (reflow) or a
   * shrinking `max` (history prune) breaks row identity, so selection
   * and highlights are dropped explicitly.
   */
  hostScrollChanged(info: {
    offsetFromBottom: number;
    maxOffsetFromBottom: number;
    viewportRows: number;
  }): CoreResult {
    const effects: SurfaceEffect[] = [];
    // every host scroll report is viewport activity for the commit settle
    // (issue #639) — even a no-op one means the scroll pipeline is live
    this.viewportVersion += 1;
    const shift = info.offsetFromBottom - info.maxOffsetFromBottom;
    const prev = this.hostScroll;
    const next = {
      offset: info.offsetFromBottom,
      max: info.maxOffsetFromBottom,
      viewportRows: info.viewportRows,
      shift,
    };
    if (!prev) {
      this.hostScroll = next;
      this.frameScroll = next;
      this.pendingScroll = null;
      this.pendingQuietWrites = 0;
      this.pendingTicks = 0;
      this.scrollProbes.clear();
      this.scrollSuppressed = false;
      this.suppressedTicks = 0;
      this.scrollQuietWrites = 0;
      // Coordinates captured before the host viewport was known are
      // engine kept rows; lift them into logical space so they keep
      // naming the same content: logical = frameTop + (keptY -
      // viewportTop), i.e. a snapshot engine (viewportTop 0) lifts by
      // `max - offset` while a local-history engine accounts for its
      // own scrollback offset.
      const vt =
        this.trySession(effects, () => this.session.history().viewportTop) ?? 0;
      const lift = next.max - next.offset - vt;
      if (lift !== 0) {
        const up = (p: ScreenPoint): ScreenPoint => ({ x: p.x, y: p.y + lift });
        if (this.selection) {
          this.selection = {
            start: up(this.selection.start),
            end: up(this.selection.end),
          };
          if (this.selectionHead) this.selectionHead = up(this.selectionHead);
          effects.push({ type: "render_set_selection", range: this.selection });
        }
        if (this.highlightRanges.length > 0) {
          this.highlightRanges = this.highlightRanges.map((r) => ({
            start: up(r.start),
            end: up(r.end),
          }));
          effects.push({ type: "render_set_highlights", ranges: this.highlightRanges });
        }
      }
      if (shift !== 0) {
        effects.push({ type: "render_set_viewport_shift", shift });
        this.schedule(effects);
      }
      return ok(effects, undefined);
    }
    // A viewport-row change means the pane resized (reflow) and a shrinking
    // max means history was pruned: stored coordinates can no longer be
    // trusted, so drop the selection and highlights explicitly rather than
    // highlight whatever now occupies those rows.
    if (
      info.viewportRows !== prev.viewportRows ||
      info.maxOffsetFromBottom < prev.max
    ) {
      this.hostScroll = next;
      this.frameScroll = next;
      this.pendingScroll = null;
      this.pendingQuietWrites = 0;
      this.pendingTicks = 0;
      this.scrollProbes.clear();
      this.scrollSuppressed = false;
      this.suppressedTicks = 0;
      this.scrollQuietWrites = 0;
      this.invalidateSelection(effects);
      effects.push({ type: "render_set_viewport_shift", shift });
      this.schedule(effects);
      return ok(effects, undefined);
    }
    this.hostScroll = next;
    // There is no transport ordering between `pane.scroll_changed` (a
    // `pane.get` poll on the events connection) and the attach
    // `Terminal` frames, and frames carry no scroll identity.
    // `hostScroll` adopts the report eagerly — it feeds the scrollbar,
    // scroll requests and invalidation only — while `frameScroll`, the
    // set every display/pointer/copy consumer reads, moves only when
    // engine content verifies the candidate window (issue #1636 audit).
    // On engines whose content is not the host viewport the
    // verification cannot run, so reported metrics bind eagerly
    // exactly like before.
    // only an offset change re-anchors the displayed window; append-only
    // reports (`max` grows) preserve the logical row mapping, so they do
    // not reset the quiet-write gate
    if (info.offsetFromBottom !== prev.offset) {
      this.scrollQuietWrites = 0;
      // a re-anchored viewport invalidates any pending identity-break
      // strikes: mismatches observed under the old offset say nothing
      // about the new one (issue #1636 audit)
      for (const slices of this.selectionCache.values()) {
        for (const entry of slices.values()) entry.strikes = 0;
      }
    }
    // Same reported top does not imply the displayed window caught up.
    if (this.pendingScroll?.shift === shift) {
      this.pendingScroll = next;
      return ok(effects, undefined);
    }
    if (this.frameScroll?.shift === shift) {
      this.frameScroll = next;
      this.pendingScroll = null;
      this.pendingTicks = 0;
      this.pendingQuietWrites = 0;
      return ok(effects, undefined);
    }
    if (!this.bindingVerifiable(effects)) {
      this.bindFrameScroll(next, effects);
      return ok(effects, undefined);
    }
    const check = this.checkScrollContent(next, effects);
    if (check === "match") {
      // frame-first ordering: the post-scroll frame already landed, so
      // the reported window is content-verified — refresh anchors for
      // the next report while they are provably correct
      this.bindFrameScroll(next, effects);
      this.clearScrollSuppressed(effects);
      this.captureScrollProbes(effects);
    } else {
      // report-first ordering or unverifiable content: keep the
      // confirmed binding while the matching frame is in flight;
      // `write()` resolves the candidate, and overlays stay up only
      // while content provably still sits on the confirmed window
      this.pendingScroll = next;
      this.pendingQuietWrites = 0;
      this.pendingTicks = 0;
      const verifiedOld = this.frameScroll
        ? this.checkScrollContent(this.frameScroll, effects) === "match"
        : false;
      if (!verifiedOld) {
        this.setScrollSuppressed(true, effects);
      }
    }
    return ok(effects, undefined);
  }

  /** drop selection state whose history coordinates are no longer
   *  trustworthy (resize/reflow/prune, issue #436) */
  private invalidateSelection(effects: SurfaceEffect[]): void {
    this.drag = null;
    this.selectionCache.clear();
    if (this.selection) {
      this.selection = null;
      this.selectionHead = null;
      effects.push({ type: "render_set_selection", range: null });
      effects.push({ type: "selection_change", text: null });
    }
    if (this.highlightRanges.length > 0) {
      this.highlightRanges = [];
      effects.push({ type: "render_set_highlights", ranges: [] });
    }
    // stored coordinates are untrustworthy now: any playing selection
    // response must stop rather than paint whatever rows moved into its
    // place (issue #441)
    effects.push({ type: "render_selection_fx", kind: "cancel" });
  }

  // ---- logical-row selection text cache (issue #1636) -------------------
  //
  // On the viewport-snapshot attach stream the engine holds no scrollback:
  // every host scroll rewrites its rows, so `textOf` only resolves rows
  // inside the current viewport. Selection coordinates are logical kept
  // rows; this cache preserves each covered row's slice text — captured
  // while the row is displayed — so copy/`selection_change` keep returning
  // the selected text after the rows scroll away. Assembly replicates the
  // engine formatter exactly: per-row `textOf` slices joined by "\n"
  // except wrap continuations, trailing empty rows dropped (verified
  // against `textOf` in surfaceCore tests).

  /** the x-slice a logical row contributes to `range` — the same
   *  coverage rule the scene's `eachCell` paints (ordered ranges:
   *  first row starts at `start.x`, last ends at `end.x`) */
  private rowSlice(
    range: ScreenRange,
    y: number,
  ): { from: number; to: number } | null {
    const m = this.metrics;
    if (!m) return null;
    const lo = Math.min(range.start.y, range.end.y);
    const hi = Math.max(range.start.y, range.end.y);
    if (y < lo || y > hi) return null;
    const top = range.start.y <= range.end.y ? range.start : range.end;
    const bottom = range.start.y <= range.end.y ? range.end : range.start;
    return {
      from: y === lo ? top.x : 0,
      to: y === hi ? bottom.x : m.cols - 1,
    };
  }

  /** capture the covered slice text + wrap flag for every resolvable
   *  row of `range`; rows outside the viewport keep whatever was
   *  captured earlier (or stay uncached until they are displayed) */
  private cacheSelectionRows(range: ScreenRange, effects: SurfaceEffect[]): void {
    const hs = this.frameScroll;
    const m = this.metrics;
    if (!hs || !m) return;
    // capture would read rows the confirmed metrics do not describe —
    // keep whatever was captured while consistent (issue #1636 audit)
    if (this.scrollSuppressed) return;
    const top = hs.max - hs.offset;
    // only rows inside the reported viewport are readable — clamp
    // the scan so large selections stay O(viewport), not O(selection)
    const y0 = Math.max(
      Math.min(range.start.y, range.end.y),
      top,
    );
    const y1 = Math.min(
      Math.max(range.start.y, range.end.y),
      top + hs.viewportRows - 1,
    );
    for (let y = y0; y <= y1; y++) {
      const slice = this.rowSlice(range, y);
      if (!slice) continue;
      const key = `${slice.from},${slice.to}`;
      let rows = this.selectionCache.get(y);
      if (rows?.has(key)) continue;
      const engineY = this.engineRowForLogical(y, effects);
      if (engineY === null) continue;
      const er: ScreenRange = {
        start: { x: slice.from, y: engineY },
        end: { x: slice.to, y: engineY },
      };
      const text = this.trySession(effects, () => this.session.textOf(er));
      const continues = this.trySession(effects, () =>
        this.session.rowContinues(engineY),
      );
      if (text === undefined) return; // dead engine: fail() already recorded
      if (!rows) {
        rows = new Map();
        this.selectionCache.set(y, rows);
      }
      rows.set(key, {
        text,
        continues: continues ?? null,
        strikes: 0,
      });
    }
  }

  /** recompute cached slice text for rows still inside the viewport —
   *  heals entries written while scroll metrics and frame content were
   *  briefly inconsistent (the `pane.scroll_changed`/snapshot ordering
   *  race, issue #1636). Rows that left the viewport keep their last
   *  captured text: scrollback lines are immutable once written.
   *
   *  Row identity (issue #1636 audit): upstream exposes only
   *  `{offset_from_bottom, max_offset_from_bottom, viewport_rows}` — no
   *  scrollback generation — so an append+prune at the scrollback cap
   *  leaves `max` unchanged while every kept row shifts one position.
   *  Scrollback rows (`y < max`) are immutable by contract, so a cached
   *  scrollback row whose re-read differs is a candidate identity
   *  break — but attach frames carry no scroll identity, so one re-read
   *  can still observe pre-scroll content. The break is trusted only
   *  after the mismatch persists across two settled revalidations
   *  (strikes reset on every offset change); then the whole cache and
   *  any selection anchored in it are dropped, matching the
   *  shrink/`viewportRows` path. Screen rows (`y >= max`) repaint
   *  legitimately and are only refreshed. */
  private revalidateSelectionCache(effects: SurfaceEffect[]): void {
    const hs = this.frameScroll;
    if (!hs || this.selectionCache.size === 0) return;
    const top = hs.max - hs.offset;
    for (const [y, slices] of this.selectionCache) {
      const rel = y - top;
      if (rel < 0 || rel >= hs.viewportRows) continue;
      const engineY = this.engineRowForLogical(y, effects);
      if (engineY === null) continue;
      const scrollbackRow = y < hs.max;
      if (this.scrollSuppressed && !scrollbackRow) continue;
      for (const [key, entry] of slices) {
        const comma = key.indexOf(",");
        const from = Number(key.slice(0, comma));
        const to = Number(key.slice(comma + 1));
        const er: ScreenRange = {
          start: { x: from, y: engineY },
          end: { x: to, y: engineY },
        };
        const text = this.trySession(effects, () => this.session.textOf(er));
        const continues = this.trySession(effects, () =>
          this.session.rowContinues(engineY),
        );
        if (text === undefined) return;
        const nextContinues = continues ?? null;
        if (scrollbackRow && (entry.text !== text || entry.continues !== nextContinues)) {
          // A mismatch can be a real identity shift (append+prune at the
          // scrollback cap) or simply engine content that still lags the
          // reported metrics — attach frames carry no scroll identity, so
          // a write-count gate cannot prove freshness (issue #1636 audit,
          // observed as a mid-gesture selection drop on edge auto-scroll).
          // Strikes reset on every offset change, so only a mismatch that
          // survives a settled viewport twice in a row is trusted as an
          // identity break; transient lag resolves on the next frame.
          entry.strikes += 1;
          if (entry.strikes >= 2) {
            this.invalidateSelection(effects);
            return;
          }
          continue;
        }
        entry.strikes = 0;
        entry.text = text;
        entry.continues = nextContinues;
      }
    }
  }

  // ---- scroll-binding verification (issue #1636 audit) -------------------
  //
  // `pane.scroll_changed` is a `pane.get` poll on the events connection
  // and the attach `Terminal` frames arrive on a different socket with
  // no shared identity — both orderings are real and the frame usually
  // lands first. `hostScroll` adopts every report eagerly for the
  // scrollbar/scroll-request path only; `frameScroll` — the set every
  // display, pointer and copy consumer reads — moves only when engine
  // content proves the candidate window. Verification accumulates
  // logical-row `textOf` probes while the binding is confirmed; a
  // scrollback-anchor contradiction or wholesale non-blank mismatch
  // means the content drifted (or the candidate is wrong), which
  // suppresses overlays until a report or timeout resolves it.

  /** whether scroll-binding verification can run — only the snapshot
   *  attach engine (no kept scrollback) holds exactly the reported
   *  viewport, so only there do logical rows resolve to engine rows
   *  deterministically. Local-history engines keep the eager-adopt
   *  contract: their content is not the host viewport at all. */
  private bindingVerifiable(effects: SurfaceEffect[]): boolean {
    const history = this.trySession(effects, () => this.session.history());
    return history !== undefined && history.scrollback === 0;
  }

  /** compare engine content against candidate metrics `m`: resolve
   *  every accumulated probe to the engine row `m` puts at that
   *  logical row and compare full-row text. Scrollback probes are
   *  immutable, so one contradiction is `"mismatch"`; `"match"` needs
   *  at least one non-blank agreement (one scrollback probe, or two
   *  screen probes — a lone screen row can coincide); everything else
   *  — no probes, no resolvable rows, only blanks — is `"unknown"`
   *  and must never be read as proof. */
  private checkScrollContent(
    m: { offset: number; max: number; viewportRows: number; shift: number },
    effects: SurfaceEffect[],
  ): "match" | "mismatch" | "unknown" {
    const history = this.trySession(effects, () => this.session.history());
    const metrics = this.metrics;
    if (history === undefined || !metrics) return "unknown";
    // A repeated probe must never outweigh contradictory selected text.
    const range = this.selection;
    if (range) {
      const top = m.max - m.offset;
      const lo = Math.max(top, Math.min(range.start.y, range.end.y));
      const hi = Math.min(top + m.viewportRows - 1, Math.max(range.start.y, range.end.y));
      for (let y = lo; y <= hi; y++) {
        const slice = this.rowSlice(range, y);
        if (!slice) continue;
        const entry = this.selectionCache.get(y)?.get(`${slice.from},${slice.to}`);
        if (!entry) continue;
        const row = history.viewportTop + y - top;
        const text = this.trySession(effects, () => this.session.textOf({
          start: { x: slice.from, y: row },
          end: { x: slice.to, y: row },
        }));
        if (text !== entry.text) return "mismatch";
      }
    }
    let resolved = 0;
    let nonBlank = 0;
    let scrollbackMatched = 0;
    let screenMatched = 0;
    let contradicted = false;
    for (const [y, probe] of this.scrollProbes) {
      const rel = y - (m.max - m.offset);
      if (rel < 0 || rel >= m.viewportRows) continue;
      const ey = history.viewportTop + rel;
      if (ey < 0 || ey >= history.total) continue;
      resolved += 1;
      const er: ScreenRange = {
        start: { x: 0, y: ey },
        end: { x: metrics.cols - 1, y: ey },
      };
      const got = this.trySession(effects, () => this.session.textOf(er));
      if (got === undefined) return "unknown"; // dead engine: fail() recorded
      if (probe.text === "") continue; // blank rows match anywhere
      nonBlank += 1;
      if (got === probe.text) {
        if (probe.scrollback) scrollbackMatched += 1;
        else screenMatched += 1;
      } else if (probe.scrollback) {
        contradicted = true;
      }
    }
    if (resolved === 0) return "unknown";
    if (contradicted) return "mismatch";
    if (scrollbackMatched > 0 || screenMatched >= 2) return "match";
    // every non-blank anchor contradicts: the engine viewport holds
    // wholesale different content — a scroll transit or a real
    // repaint, never ordinary row noise. Treat it like a contradiction
    // so overlays suppress instead of projecting a stale window;
    // repaints of identical text still match above.
    if (nonBlank > 0 && scrollbackMatched + screenMatched === 0) {
      return "mismatch";
    }
    return "unknown";
  }

  /** (re)capture full-row text anchors for the confirmed viewport —
   *  up to eight evenly spaced logical rows plus whatever earlier
   *  anchors are still near the window. Runs only while the binding
   *  is clean, so anchors always describe content the confirmed
   *  metrics actually produced. */
  private captureScrollProbes(effects: SurfaceEffect[]): void {
    const f = this.frameScroll;
    const m = this.metrics;
    if (!f || !m) return;
    // suppressed means content is not proven to sit on the confirmed
    // window — anchoring now would poison verification
    if (this.scrollSuppressed) return;
    const top = f.max - f.offset;
    const vr = Math.max(1, f.viewportRows);
    const seen = new Set<number>();
    for (let i = 0; i < 8; i++) {
      const y = top + Math.floor((i * (vr - 1)) / 7);
      if (seen.has(y)) continue;
      seen.add(y);
      const yu = Math.max(0, y);
      const engineY = this.engineRowForLogical(yu, effects);
      if (engineY === null) continue;
      const er: ScreenRange = {
        start: { x: 0, y: engineY },
        end: { x: m.cols - 1, y: engineY },
      };
      const text = this.trySession(effects, () => this.session.textOf(er));
      if (text === undefined) return; // dead engine: fail() recorded
      this.scrollProbes.set(yu, { text, scrollback: yu < f.max });
    }
    // bound the anchor set to the neighbourhood future scrolls can
    // reach; distant anchors can never resolve anyway
    const lo = top - vr * 8;
    const hi = top + vr * 2;
    for (const y of [...this.scrollProbes.keys()]) {
      if (y < lo || y > hi) this.scrollProbes.delete(y);
    }
    if (this.scrollProbes.size > 160) {
      // pathological growth — drop everything and let the next quiet
      // write rebuild a fresh, small anchor set
      this.scrollProbes.clear();
    }
  }

  /** adopt `next` as the content-confirmed metric set: move the frame
   *  binding, drop any pending candidate and re-issue the renderer
   *  shift when it moved. Overlay suppression is the caller's decision:
   *  a content-verified bind clears it, a bounded-fallback bind keeps
   *  it until engine content proves the adopted window */
  private bindFrameScroll(
    next: { offset: number; max: number; viewportRows: number; shift: number },
    effects: SurfaceEffect[],
  ): void {
    const oldShift = this.frameScroll?.shift;
    this.frameScroll = next;
    this.pendingScroll = null;
    this.pendingQuietWrites = 0;
    this.pendingTicks = 0;
    if (oldShift !== next.shift) {
      effects.push({ type: "render_set_viewport_shift", shift: next.shift });
    }
    this.schedule(effects);
  }

  /** hide selection/highlight projections while the frame binding is
   *  unverified — the stored logical ranges are untouched, so a later
   *  bind restores them verbatim */
  private setScrollSuppressed(on: boolean, effects: SurfaceEffect[]): void {
    if (this.scrollSuppressed === on) return;
    this.scrollSuppressed = on;
    this.suppressedTicks = 0;
    if (on) {
      if (this.selection) {
        effects.push({ type: "render_set_selection", range: null });
      }
      if (this.highlightRanges.length > 0) {
        effects.push({ type: "render_set_highlights", ranges: [] });
      }
      effects.push({ type: "render_selection_fx", kind: "cancel" });
      this.schedule(effects);
    }
  }

  /** re-emit the stored overlay ranges after a suppression lifts —
   *  the renderer projects them under the current frame shift, so they
   *  land on the same logical rows they always covered */
  private restoreScrollOverlays(effects: SurfaceEffect[]): void {
    if (this.selection) {
      effects.push({ type: "render_set_selection", range: this.selection });
    }
    if (this.highlightRanges.length > 0) {
      effects.push({ type: "render_set_highlights", ranges: this.highlightRanges });
    }
  }

  /** lift a drift suppression once content provably matches the
   *  confirmed window again — used when a pending report's frame turns
   *  out to be a stale in-flight repaint */
  private clearScrollSuppressed(effects: SurfaceEffect[]): void {
    if (!this.scrollSuppressed) return;
    this.scrollSuppressed = false;
    this.suppressedTicks = 0;
    this.restoreScrollOverlays(effects);
    this.schedule(effects);
  }

  /** per-write scroll-binding step: resolve a pending report against
   *  arriving frames, detect content drift ahead of its report, and
   *  keep cache/probe maintenance behind the quiet gate */
  private advanceScrollBinding(effects: SurfaceEffect[]): void {
    if (!this.bindingVerifiable(effects)) {
      // eager-adopt fallback for non-snapshot engines: reported
      // metrics are the only truth available (pre-audit contract)
      if (this.pendingScroll) {
        this.bindFrameScroll(this.pendingScroll, effects);
        this.clearScrollSuppressed(effects);
      }
      return;
    }
    const pending = this.pendingScroll;
    if (pending) {
      this.pendingQuietWrites += 1;
      const check = this.checkScrollContent(pending, effects);
      if (check === "match") {
        // the pending report's viewport frame landed — a verified
        // bind is also the moment fresh anchors are guaranteed
        // correct, so re-capture them for the next report (idle panes
        // stall the quiet-write gate, which would leave the next
        // scroll unverifiable and suppress overlays for a full tick
        // timeout)
        this.bindFrameScroll(pending, effects);
        this.clearScrollSuppressed(effects);
        this.captureScrollProbes(effects);
        return;
      }
      if (check === "mismatch") {
        // a stale in-flight frame or an intermediate scroll position:
        // if content provably sits on the confirmed window again the
        // paint is consistent and overlays may return while the real
        // frame is still in flight
        if (this.frameScroll) {
          if (this.checkScrollContent(this.frameScroll, effects) === "match") {
            this.clearScrollSuppressed(effects);
            this.captureScrollProbes(effects);
          } else {
            this.setScrollSuppressed(true, effects);
          }
        }
      } else {
        this.setScrollSuppressed(true, effects);
      }
      // bounded fallback: adopt the latest reported metrics when
      // verification cannot converge — write counts bound the wait
      // but never prove identity, so the adopted window stays
      // suppressed until a frame's content verifies it
      if (this.pendingQuietWrites >= SCROLL_QUIET_WRITES && this.hostScroll) {
        this.bindFrameScroll(this.hostScroll, effects);
        this.setScrollSuppressed(true, effects);
      }
      return;
    }
    if (this.scrollSuppressed) {
      // drift suppression with no pending report: re-check on every
      // frame so content that settles back onto the confirmed window
      // restores overlays immediately; the tick timeout covers drift
      // no report ever resolves
      if (this.frameScroll) {
        if (this.checkScrollContent(this.frameScroll, effects) === "match") {
          this.clearScrollSuppressed(effects);
          this.captureScrollProbes(effects);
        }
      }
      return;
    }
    // drift detection: content moved without its report yet — the
    // frame-first ordering. Selected text is binding evidence even on
    // a mutable screen; unrelated screen noise is not.
    if (
      this.frameScroll &&
      this.checkScrollContent(this.frameScroll, effects) === "mismatch"
    ) {
      this.setScrollSuppressed(true, effects);
    }
  }

  /** per-tick bounds for the two waits `write()` cannot see on an
   *  idle pane: a pending report whose frame never arrives, and a
   *  drift suppression no scroll report ever resolves */
  private advanceScrollTicks(effects: SurfaceEffect[]): void {
    if (this.pendingScroll) {
      this.pendingTicks += 1;
      if (this.pendingTicks >= SCROLL_PENDING_MAX_TICKS && this.hostScroll) {
        this.bindFrameScroll(this.hostScroll, effects);
        this.setScrollSuppressed(true, effects);
      }
    }
    if (this.scrollSuppressed && !this.pendingScroll) {
      this.suppressedTicks += 1;
      if (
        this.suppressedTicks >= SCROLL_SUPPRESS_MAX_TICKS &&
        this.selection === null
      ) {
        // No scroll report ever arrived, so the reported metrics
        // stand — the open question is only row identity, and that is
        // settled by evidence (the strike path drops a selection whose
        // cached rows contradict), never by tick count. While a
        // selection still covers rows the binding stays suppressed:
        // restoring it now could paint or copy whatever content
        // drifted into its place, and a delayed report must still be
        // able to restore the original selection verbatim. Once no
        // selection remains, stale highlights are invalidated rather
        // than repainted on the wrong rows, the anchors rebuild on the
        // content actually present, and the suppression lifts
        // (issue #1636 audit).
        this.invalidateSelection(effects);
        this.clearScrollSuppressed(effects);
        this.captureScrollProbes(effects);
      }
    }
  }

  /** the canonical text of `range`: live `textOf` on local kept
   *  history, cache-assembled on the snapshot attach stream. Returns
   *  `""` when a covered row has no verified text (never displayed) —
   *  callers treat it like an empty selection rather than emit wrong
   *  bytes. */
  private selectionText(range: ScreenRange, effects: SurfaceEffect[]): string {
    if (!this.hostScroll) {
      return this.trySession(effects, () => this.session.textOf(range)) ?? "";
    }
    // an unverified binding cannot prove which logical rows the cache
    // describes — report nothing rather than wrong bytes (issue #1636
    // audit)
    if (this.scrollSuppressed) return "";
    const m = this.metrics;
    if (!m) return "";
    this.cacheSelectionRows(range, effects);
    // user reads are the moment anchors matter most — a select-then-
    // scroll sequence verifies its next report against these
    this.captureScrollProbes(effects);
    const parts: { text: string; continues: boolean }[] = [];
    const y0 = Math.min(range.start.y, range.end.y);
    const y1 = Math.max(range.start.y, range.end.y);
    for (let y = y0; y <= y1; y++) {
      const slice = this.rowSlice(range, y);
      if (!slice) continue;
      const key = `${slice.from},${slice.to}`;
      const entry = this.selectionCache.get(y)?.get(key);
      if (!entry) return "";
      parts.push({ text: entry.text, continues: entry.continues === true });
    }
    // trailing rows with no text are dropped by the engine formatter;
    // wrap continuations join without a separator
    while (parts.length > 0 && parts[parts.length - 1]!.text === "") {
      parts.pop();
    }
    let out = "";
    for (let k = 0; k < parts.length; k++) {
      if (k > 0 && !parts[k]!.continues) out += "\n";
      out += parts[k]!.text;
    }
    return out;
  }

  /** the measured cell grid, or null before the first render metrics arrive */
  cellMetrics(): SurfaceMetrics | null {
    return this.metrics;
  }

  /**
   * Client point -> cell under it, in the surface's own cell space
   * (col 0..cols-1, row 0..rows-1 of the *visible* viewport).
   */
  cellAtClientPoint(
    clientX: number,
    clientY: number,
    rect: SurfaceRect,
  ): CoreResult<{ col: number; row: number } | null> {
    const m = this.metrics;
    if (!m) return nofx(null);
    const col = Math.floor((clientX - rect.left) / m.cellW);
    const row = Math.floor((clientY - rect.top) / m.cellH);
    if (col < 0 || col >= m.cols || row < 0 || row >= m.rows) {
      return nofx(null);
    }
    return nofx({ col, row });
  }

  /**
   * The OSC 8 hyperlink URI under a visible-viewport cell — the local
   * engine's own hyperlink refs (issue #1374). `pane.link.resolve`
   * deliberately excludes OSC 8 regions, so hover/press detection for
   * them is client-side; activation still goes through
   * `pane.link.activate` so the server stays the URL authority.
   */
  hyperlinkUriAtViewportCell(col: number, row: number): string | null {
    const m = this.metrics;
    if (!m || col < 0 || col >= m.cols || row < 0 || row >= m.rows) return null;
    if (this.scrollSuppressed) return null;
    const effects: SurfaceEffect[] = [];
    const top = this.effectiveViewportTop(effects);
    if (top === undefined) return null;
    const engineY = this.engineRowForLogical(top + row, effects);
    if (engineY === null) return null;
    return (
      this.trySession(effects, () =>
        this.session.hyperlinkUriAt({ x: col, y: engineY }),
      ) ?? null
    );
  }

  /** screen point (viewportTop + visible row) under a client point */
  private cellAt(
    clientX: number,
    clientY: number,
    rect: SurfaceRect,
    effects: SurfaceEffect[],
  ): ScreenPoint | null {
    if (this.scrollSuppressed) return null;
    const m = this.metrics;
    if (!m) return null;
    const col = Math.floor((clientX - rect.left) / m.cellW);
    const row = Math.floor((clientY - rect.top) / m.cellH);
    if (col < 0 || col >= m.cols || row < 0 || row >= m.rows) return null;
    const top = this.effectiveViewportTop(effects);
    if (top === undefined) return null;
    return { x: col, y: Math.max(0, top + row) };
  }

  /** find matches of `needle`; an empty needle clears them. Match
   *  ranges come back in logical kept-row space like selections
   *  (issue #1636) — the engine only searches the displayed viewport on
   *  the snapshot attach stream. */
  search(needle: string): CoreResult<ScreenRange[]> {
    const effects: SurfaceEffect[] = [];
    // match rows resolve through the frame binding — while it is
    // unverified the engine viewport and the logical rows disagree
    // (issue #1636 audit)
    if (this.scrollSuppressed) {
      this.searchActive = needle.length > 0;
      this.highlightRanges = [];
      effects.push({ type: "render_set_highlights", ranges: [] });
      return ok(effects, []);
    }
    // Ghostty `Surface.search` (Surface.zig:5095): empty text stops the
    // search — the `self.search != null` gate for navigate/end chords
    this.searchActive = needle.length > 0;
    const found = this.trySession(effects, () => this.session.search(needle)) ?? [];
    const matches = found.map((r) => ({
      start: { x: r.start.x, y: this.logicalRowForEngine(r.start.y, effects) },
      end: { x: r.end.x, y: this.logicalRowForEngine(r.end.y, effects) },
    }));
    this.highlightRanges = matches;
    if (!this.dead) {
      effects.push({ type: "render_set_highlights", ranges: matches });
      this.schedule(effects);
    }
    return ok(effects, matches);
  }

  /** select the next match toward older or newer rows; null when there is none */
  searchStep(toward: "older" | "newer"): CoreResult<ScreenRange | null> {
    const effects: SurfaceEffect[] = [];
    // a pending commit belongs to the drag's selection — land it before a
    // programmatic match selection replaces the range (issue #639)
    if (this.drag?.settle) this.finishCommitSettle(effects);
    // match rows resolve through the frame binding — while it is
    // unverified the step would anchor the selection to the wrong
    // logical rows (issue #1636 audit)
    if (this.scrollSuppressed) return ok(effects, null);
    const found = this.trySession(effects, () => this.session.searchStep(toward));
    if (found === undefined && this.dead) return ok(effects, null);
    const match = found
      ? {
          start: { x: found.start.x, y: this.logicalRowForEngine(found.start.y, effects) },
          end: { x: found.end.x, y: this.logicalRowForEngine(found.end.y, effects) },
        }
      : null;
    if (match) {
      this.selection = match;
      this.selectionHead = match.end;
      this.cacheSelectionRows(match, effects);
      this.captureScrollProbes(effects);
      effects.push({ type: "render_set_selection", range: match });
    }
    effects.push({ type: "render_invalidate" });
    this.schedule(effects);
    return ok(effects, match);
  }

  /** the theme changed: engine colours and renderer defaults follow */
  setColors(colors: GhosttyThemeColors): CoreResult {
    const effects: SurfaceEffect[] = [];
    this.colors = colors;
    try {
      this.session.setColors(engineColors(colors));
    } catch (error) {
      this.fail(error, effects);
      // the original still schedules a frame after a failed applyColors
      this.schedule(effects);
      return ok(effects, undefined);
    }
    effects.push({
      type: "render_set_colors",
      foreground: colors.foreground,
      background: colors.background,
      cursor: colors.cursor,
      ...(colors.cursorText !== undefined ? { cursorText: colors.cursorText } : {}),
    });
    this.schedule(effects);
    return ok(effects, undefined);
  }

  setBackgroundOpacity(alpha: number): CoreResult {
    const effects: SurfaceEffect[] = [];
    effects.push({ type: "render_set_background_opacity", alpha });
    this.schedule(effects);
    return ok(effects, undefined);
  }

  setReadOnly(readOnly: boolean): CoreResult {
    const effects: SurfaceEffect[] = [];
    this.readOnly = readOnly;
    return ok(effects, undefined);
  }

  /** font settings changed: re-measure the cell grid and resize the engine */
  setFont(next: {
    fontFamily?: string;
    fontSize?: number;
    lineHeight?: number | null;
  }): CoreResult {
    const effects: SurfaceEffect[] = [];
    if (next.fontFamily !== undefined) this.fontFamily = next.fontFamily;
    if (next.fontSize !== undefined) this.fontSize = next.fontSize;
    if (next.lineHeight === null) this.lineHeight = undefined;
    else if (next.lineHeight !== undefined) this.lineHeight = next.lineHeight;
    effects.push({
      type: "render_set_font",
      fontFamily: this.fontFamily,
      fontSize: this.fontSize,
    });
    // The host re-probes and calls measure() with fresh values.
    return ok(effects, undefined);
  }

  /** pane mouse-report state pushed by the host; null = unknown */
  setMouseCapture(enabled: boolean | null): CoreResult {
    this.paneMouseCapture = enabled;
    return nofx(undefined);
  }

  /**
   * herdr `DirectTerminalKeyboardProtocol` — the pane's keyboard encoding
   * state the rendered attach stream cannot carry (issue #1429). kitty
   * flags go through `CSI =flags;1u` (absolute set on the flag stack's
   * current level — pushes never reach this engine, so the stack stays at
   * index 0); modifyOtherKeys goes through `CSI >4;levelm` (ghostty-vt
   * represents only level 2, every other level resets the flag).
   */
  setKeyboardProtocol(flags: number, modifyOtherKeysLevel: number): CoreResult {
    const effects: SurfaceEffect[] = [];
    try {
      this.session.write(`\x1b[=${flags & 0x1f};1u\x1b[>4;${modifyOtherKeysLevel}m`);
    } catch (error) {
      this.fail(error, effects);
    }
    return ok(effects, undefined);
  }

  dispose(): CoreResult {
    this.disposed = true;
    return ok([], undefined);
  }

  // ---- measurement -----------------------------------------------------------

  /**
   * Turn probed font/host metrics into the cell grid: resize the engine,
   * hand metrics to the painter, notify the host. No-op when unchanged.
   */
  measure(input: SurfaceMeasureInput): CoreResult {
    const effects: SurfaceEffect[] = [];
    const fontSize = this.fontSize;
    const cellW = input.advance > 0 ? input.advance : fontSize * 0.6;
    // lineHeight is a truthy check in the original: 0 falls back to the probe
    const cellH = this.lineHeight
      ? fontSize * this.lineHeight
      : input.probeLineHeight > 0
        ? input.probeLineHeight
        : fontSize * 1.2;
    const cols = Math.max(1, Math.floor(input.hostWidth / cellW));
    const rows = Math.max(1, Math.floor(input.hostHeight / cellH));
    const next: SurfaceMetrics = { cols, rows, cellW, cellH };
    const same =
      this.metrics &&
      this.metrics.cols === cols &&
      this.metrics.rows === rows &&
      this.metrics.cellW === cellW &&
      this.metrics.cellH === cellH;
    if (same) return ok(effects, undefined);
    this.metrics = next;
    const resized = this.trySession(effects, () => {
      this.session.resize(cols, rows, cellW, cellH);
    });
    if (resized === undefined && this.dead) return ok(effects, undefined);
    effects.push({
      type: "render_set_metrics",
      metrics: { cols, rows, cellW, cellH, dpr: input.dpr },
    });
    effects.push({ type: "resize", cols, rows });
    this.schedule(effects);
    return ok(effects, undefined);
  }

  // ---- frame tick -------------------------------------------------------------

  /** one display frame: drag upkeep, hover/drag flush, cursor, paint */
  tick(): CoreResult {
    const effects: SurfaceEffect[] = [];
    if (this.disposed) return ok(effects, undefined);
    try {
      // history() may fail on a dead engine — same guard as before
      this.session.history();
      let cursor: ReturnType<GhosttySession["cursorState"]> | null = null;
      try {
        cursor = this.session.cursorState();
      } catch {
        /* the frame below reports a dead engine */
      }
      if (cursor?.visible) this.lastCursor = { x: cursor.x, y: cursor.y };
      this.flushHoverMotion(effects);
      this.flushDragMotion(effects);
      // bound the two waits `write()` cannot see on an idle pane: a
      // pending report whose frame never arrives, and a drift
      // suppression no scroll report ever resolves (issue #1636 audit)
      this.advanceScrollTicks(effects);
      this.tickDragSelection(effects);
      const blinking = cursor?.visible === true && cursor.blinking;
      effects.push({
        type: "render_set_cursor_visible",
        visible: !this.cursorSuppressed && (!blinking || this.cursorPhase),
      });
      effects.push({ type: "render_collect" });
      effects.push({ type: "render_frame" });
      if (blinking && this.blinkTimerArmed === false) {
        effects.push({ type: "blink_arm", delay_ms: BLINK_DELAY_MS });
        this.blinkTimerArmed = true;
      } else if (!blinking && this.blinkTimerArmed) {
        effects.push({ type: "blink_disarm" });
        this.blinkTimerArmed = false;
        this.cursorPhase = true;
      }
    } catch (error) {
      this.fail(error, effects);
    }
    return ok(effects, undefined);
  }

  /**
   * Per-frame upkeep for an in-flight select drag (issues #433/#436): the
   * moving end is re-derived from the last pointer position in cell units,
   * so host-driven viewport moves — edge auto-scroll, wheel, `pane.scroll` —
   * keep extending the range without the pointer moving. While the pointer
   * sits in the edge zone a `scroll_request` asks the host to keep
   * scrolling; the schedule effect keeps the rAF chain alive only then.
   */
  private tickDragSelection(effects: SurfaceEffect[]): void {
    const drag = this.drag;
    if (!drag || drag.kind !== "select" || !drag.pointer) return;
    const settling = drag.settle != null;
    // the selection was cleared or replaced while the commit was pending —
    // the gesture is over without a commit (issue #639)
    if (settling && this.selection === null) {
      this.drag = null;
      return;
    }
    const end = this.dragEndCell(drag, effects);
    if (end) {
      const range = ordered(drag.anchor, end);
      const wasPainted = this.paintedSelection() !== null;
      const same =
        this.selection !== null &&
        this.selection.start.x === range.start.x &&
        this.selection.start.y === range.start.y &&
        this.selection.end.x === range.end.x &&
        this.selection.end.y === range.end.y;
      this.selection = range;
      this.selectionHead = end;
      // rows passing through the viewport mid-drag are only readable
      // now — capture their slice text before they scroll away
      this.cacheSelectionRows(range, effects);
      this.captureScrollProbes(effects);
      const empty = rangeEmpty(range);
      if (!same) {
        effects.push({ type: "render_set_selection", range: empty ? null : range });
      }
      // a reverse drag that shrank to nothing and grows again re-fires
      // the enter response (issue #441); a settling gesture is already
      // released, so it earns no enter
      if (!wasPainted && !empty && !settling) {
        effects.push({ type: "render_selection_fx", kind: "enter" });
      }
    }
    if (settling) {
      this.tickCommitSettle(drag, effects);
      return;
    }
    if (drag.edge) {
      // Host-driven viewport (attach/observe): ask for an absolute
      // `pane.scroll` target through `scroll_viewport_request` — the
      // same effect the keyboard scroll chords emit (issue #1636). A
      // relative `scroll_request` here would fall back to a local
      // engine scroll that desyncs the engine viewport from the host's
      // authoritative offset and lands selection/highlights on unrelated
      // rows. Without a host viewport the relative request stays the
      // contract — the host maps it onto `pane.scroll` or the local
      // kept history (issue #1603).
      if (this.hostScroll) {
        // NB: push directly — `requestScrollViewport` would schedule a
        // second frame; the edge branch schedules once below.
        const max = this.maxOffset(effects);
        if (max !== undefined) {
          const cur = this.currentOffset();
          const delta =
            drag.edge.direction === "up" ? drag.edge.lines : -drag.edge.lines;
          const target = Math.min(Math.max(cur + delta, 0), max);
          if (target !== cur) {
            effects.push({ type: "scroll_viewport_request", rows: target });
          }
        }
      } else {
        effects.push({
          type: "scroll_request",
          direction: drag.edge.direction,
          lines: drag.edge.lines,
        });
      }
      drag.scrolled = true;
      this.schedule(effects);
    }
  }

  /**
   * Post-release settle for a select drag that coincided with host scroll
   * (issue #639): each tick re-derives the moving end against the freshest
   * viewport shift, so when the in-flight `pane.scroll` flush lands the
   * stored range — and therefore the committed `textOf` — covers exactly
   * the rows the user saw selected. The commit fires after
   * `COMMIT_SETTLE_QUIET_TICKS` frames without viewport activity, or at
   * `COMMIT_SETTLE_MAX_TICKS` so continuous scrolling cannot hold it.
   */
  private tickCommitSettle(
    drag: NonNullable<SurfaceCore["drag"]>,
    effects: SurfaceEffect[],
  ): void {
    const settle = drag.settle;
    if (!settle) return;
    settle.ticks += 1;
    if (this.viewportVersion !== settle.lastVersion) {
      settle.lastVersion = this.viewportVersion;
      settle.quiet = 0;
    } else {
      settle.quiet += 1;
    }
    if (settle.quiet < COMMIT_SETTLE_QUIET_TICKS && settle.ticks < COMMIT_SETTLE_MAX_TICKS) {
      this.schedule(effects);
      return;
    }
    this.finishCommitSettle(effects);
  }

  /**
   * Emit the deferred commit for a settled select drag (issue #639): same
   * `selection_change` → `selection_commit` → commit-fx sequence
   * `pointerUp` produces for an immediate commit, against the final
   * tracked range. A cleared/emptied selection commits nothing.
   */
  private finishCommitSettle(effects: SurfaceEffect[]): void {
    const drag = this.drag;
    this.drag = null;
    if (!drag?.settle) return;
    const sel = this.selection;
    if (!sel) return;
    const empty = sel.start.x === sel.end.x && sel.start.y === sel.end.y;
    if (empty) {
      this.selection = null;
      this.selectionHead = null;
      effects.push({ type: "render_set_selection", range: null });
      effects.push({ type: "selection_change", text: null });
    } else {
      const text = this.selectionText(sel, effects);
      effects.push({ type: "selection_change", text: text || null });
      if (text) {
        effects.push({ type: "selection_commit", text });
        effects.push({ type: "render_selection_fx", kind: "commit" });
      }
    }
    this.schedule(effects);
  }

  /**
   * The selection's moving end for an in-flight drag: the pointer's cell,
   * clamped to the visible grid and mapped through the host scroll shift,
   * so the end tracks whatever content is actually under the pointer.
   */
  private dragEndCell(
    drag: NonNullable<SurfaceCore["drag"]>,
    effects: SurfaceEffect[],
  ): ScreenPoint | null {
    // an unverified binding cannot say which logical row the pointer
    // sits on — extending the selection now would anchor it wrong
    if (this.scrollSuppressed) return null;
    const m = this.metrics;
    if (!m || !drag.pointer) return null;
    const top = this.effectiveViewportTop(effects);
    if (top === undefined) return null;
    const col = Math.floor(drag.pointer.col);
    const row = Math.floor(drag.pointer.row);
    return {
      x: Math.max(0, Math.min(m.cols - 1, col)),
      y: Math.max(0, top + Math.max(0, Math.min(m.rows - 1, row))),
    };
  }

  /**
   * Edge auto-scroll for a select drag (issue #433): holding the pointer on
   * the outermost row — or beyond the surface — scrolls toward older/newer
   * history at a bounded, distance-scaled rate; moving back inside stops
   * it and reverses direction.
   */
  private updateEdgeScroll(
    drag: NonNullable<SurfaceCore["drag"]>,
    m: SurfaceMetrics,
  ): void {
    const row = drag.pointer?.row;
    if (row === undefined) {
      drag.edge = null;
      return;
    }
    let direction: "up" | "down";
    let overshoot: number;
    if (row < 1) {
      direction = "up";
      overshoot = Math.max(0, -row);
    } else if (row >= m.rows - 1) {
      direction = "down";
      overshoot = Math.max(0, row - m.rows);
    } else {
      drag.edge = null;
      return;
    }
    drag.edge = {
      direction,
      lines: Math.min(m.rows, 1 + Math.floor(overshoot)),
    };
  }

  /** host-side blink timeout fired: flip phase and repaint next frame */
  blinkToggle(): CoreResult {
    const effects: SurfaceEffect[] = [];
    this.blinkTimerArmed = false;
    this.cursorPhase = !this.cursorPhase;
    this.schedule(effects);
    return ok(effects, undefined);
  }

  private blinkTimerArmed = false;

  // ---- focus reports / IME -----------------------------------------------------

  /** DECSET 1004 focus transitions -> CSI I / CSI O */
  reportFocus(focused: boolean): CoreResult {
    const effects: SurfaceEffect[] = [];
    const reports = this.trySession(effects, () => this.session.modes().focusReports);
    if (reports === undefined) return ok(effects, undefined);
    const bytes = focusReport(focused, reports);
    if (bytes) this.emit(bytes, effects);
    return ok(effects, undefined);
  }

  /** the cell an IME composition anchors to */
  private anchorForComposition(effects: SurfaceEffect[]): ScreenPoint | null {
    const cursor = this.trySession(effects, () => this.session.cursorState());
    if (cursor?.visible) return { x: cursor.x, y: cursor.y };
    if (this.lastCursor) return this.lastCursor;
    const m = this.metrics;
    return m ? { x: 0, y: m.rows - 1 } : null;
  }

  compositionStart(): CoreResult {
    const effects: SurfaceEffect[] = [];
    this.composition.start();
    this.imeAnchor = this.anchorForComposition(effects);
    this.positionImeAnchor(effects);
    this.positionCompositionView("", effects);
    return ok(effects, undefined);
  }

  compositionEnd(data: string): CoreResult<string | null> {
    const effects: SurfaceEffect[] = [];
    const text = this.composition.end(data);
    this.endCompositionView(effects);
    if (text) {
      const bytes = this.trySession(effects, () => this.session.inputText(text));
      if (bytes) this.emit(bytes, effects);
    }
    return ok(effects, text);
  }

  /** `beforeinput` insertText while not composing */
  beforeInputInsertText(data: string, isComposing: boolean): CoreResult {
    const effects: SurfaceEffect[] = [];
    if (this.composition.active || isComposing) return ok(effects, undefined);
    const text = this.composition.beforeInputText(data);
    if (text !== null) {
      const bytes = this.trySession(effects, () => this.session.inputText(text));
      if (bytes) this.emit(bytes, effects);
    }
    return ok(effects, undefined);
  }

  private positionImeAnchor(effects: SurfaceEffect[]): void {
    const m = this.metrics;
    const a = this.imeAnchor;
    if (!m || !a) return;
    effects.push({
      type: "ime_anchor",
      rect: {
        left: a.x * m.cellW,
        top: a.y * m.cellH,
        width: m.cellW * 16,
        height: m.cellH * 2,
      },
    });
  }

  private resetImeAnchor(effects: SurfaceEffect[]): void {
    effects.push({ type: "ime_anchor", rect: null });
  }

  private positionCompositionView(text: string, effects: SurfaceEffect[]): void {
    const m = this.metrics;
    const a = this.imeAnchor;
    if (!m || !a) {
      effects.push({ type: "ime_view_hide" });
      return;
    }
    effects.push({
      type: "ime_view",
      text,
      left: a.x * m.cellW,
      top: a.y * m.cellH,
      font: `${this.fontSize}px ${this.fontFamily}`,
      color: this.colors.foreground,
    });
  }

  private endCompositionView(effects: SurfaceEffect[]): void {
    effects.push({ type: "ime_view_hide" });
    this.resetImeAnchor(effects);
    this.imeAnchor = null;
  }

  // ---- hover / drag motion -----------------------------------------------------

  private queueHoverMotion(
    clientX: number,
    clientY: number,
    rect: SurfaceRect,
    mods: EngineMods,
    effects: SurfaceEffect[],
  ): void {
    const cell = this.cellAt(clientX, clientY, rect, effects);
    if (!cell || this.readOnly) {
      this.hoverPoint = null;
      return;
    }
    this.hoverPoint = { point: cell, mods };
    this.schedule(effects);
  }

  private flushHoverMotion(effects: SurfaceEffect[]): void {
    const pending = this.hoverPoint;
    this.hoverPoint = null;
    if (!pending || !this.metrics) return;
    if (
      this.lastHoverSent &&
      this.lastHoverSent.x === pending.point.x &&
      this.lastHoverSent.y === pending.point.y
    ) {
      return;
    }
    const modes = this.trySession(effects, () => this.session.modes());
    if (modes === undefined) return;
    const structured = this.callbacks.onMouse !== undefined;
    if ((!structured && !sendsHoverMotion(modes.mouse)) || !this.metrics) {
      return;
    }
    // an unverified binding cannot map the point to a pane row —
    // reporting one would feed the host app a wrong position
    if (this.scrollSuppressed) return;
    const hoverTop = this.effectiveViewportTop(effects);
    if (hoverTop === undefined) return;
    const cell = mouseReportCell(
      pending.point,
      hoverTop,
      this.metrics.cols,
      this.metrics.rows,
    );
    if (!cell) return;
    if (structured) {
      const mods = pending.mods;
      this.sendStructuredMouse(
        "moved",
        null,
        pending.point,
        (mods.shift ? 1 : 0) | (mods.alt ? 2 : 0) | (mods.ctrl ? 4 : 0),
        effects,
      );
      this.lastHoverSent = pending.point;
      return;
    }
    const mouse: EngineMouse = {
      action: "motion",
      col: cell.col,
      row: cell.row,
      mods: pending.mods,
    };
    try {
      const bytes = this.session.encodeMouse(mouse);
      this.emit(bytes, effects);
      this.lastHoverSent = pending.point;
    } catch (error) {
      this.fail(error, effects);
    }
  }

  private flushDragMotion(effects: SurfaceEffect[]): void {
    const pending = this.pendingDragMotion;
    this.pendingDragMotion = null;
    if (!pending || !this.metrics) return;
    if (this.callbacks.onMouse) {
      this.sendStructuredMouse("motion", pending.button, pending.point, pending.mods, effects);
    } else {
      this.sendMouse("motion", pending.button, pending.point, pending.mods, effects);
    }
  }

  // ---- keyboard -----------------------------------------------------------------

  private reportsAllKeys(effects: SurfaceEffect[]): boolean {
    const modes = this.trySession(effects, () => this.session.modes());
    if (modes === undefined) return false;
    return (modes.kittyFlags & 0b1000) !== 0;
  }

  private mouseReporting(effects: SurfaceEffect[]): boolean {
    if (this.readOnly) return false;
    if (this.paneMouseCapture !== null) return this.paneMouseCapture;
    const modes = this.trySession(effects, () => this.session.modes());
    if (modes === undefined) return false;
    return modes.mouse !== "none";
  }

  /**
   * Resolve a registry match (`context: "terminal"`, #1360) to the
   * internal chord the effects below execute. The effective registry
   * — defaults ⊕ `<config>/keybinds.json` — is the single binding
   * source; `surfaceChord`'s old hardcoded table is gone. Actions
   * outside the scroll/selection/send set return `null` and the key
   * falls through to the encoder like an unbound chord.
   */
  private chordForMatch(match: MatchedKeybind): SurfaceChord | null {
    const direction = (d: string | undefined): SelectionAdjustDirection | null =>
      d === "left" || d === "right" || d === "up" || d === "down" ||
      d === "page_up" || d === "page_down" || d === "home" || d === "end"
        ? d
        : null;
    switch (match.action.id) {
      case "terminal.scroll_page_up": return { type: "scroll_page", up: true };
      case "terminal.scroll_page_down": return { type: "scroll_page", up: false };
      case "terminal.scroll_to_top": return { type: "scroll_viewport_top" };
      case "terminal.scroll_to_bottom": return { type: "scroll_viewport_bottom" };
      case "terminal.scroll_to_selection": return { type: "scroll_to_selection" };
      case "terminal.select_all": return { type: "select_all" };
      case "terminal.adjust_selection": {
        const d = direction(match.arg);
        return d === null ? null : { type: "adjust_selection", direction: d };
      }
      case "terminal.paste_selection": return { type: "paste_selection" };
      case "terminal.write_screen_file": return { type: "write_file", loc: "screen" };
      case "terminal.write_scrollback_file": return { type: "write_file", loc: "scrollback" };
      case "terminal.write_selection_file": return { type: "write_file", loc: "selection" };
      case "terminal.search_selection": return { type: "search_selection" };
      case "terminal.navigate_search": {
        // Ghostty `navigate_search` argument (Surface.zig:5148): `.next`
        // selects newest→oldest (`ScreenSearch.Select.next`) = toward
        // older rows; `.previous` = toward newer rows
        const toward = match.arg === "next" ? "older" : match.arg === "previous" ? "newer" : null;
        return toward === null ? null : { type: "navigate_search", toward };
      }
      case "terminal.end_search": return { type: "end_search" };
      default: return null;
    }
  }

  keyDown(input: KeyInput): CoreResult {
    const effects: SurfaceEffect[] = [];
    if (this.composition.active) return ok(effects, undefined);
    // Terminal scroll/selection/send chords resolve through the
    // canonical effective registry (shared/keybinds.json `context:
    // "terminal"`, issue #1360) — checked before the meta
    // early-return: `super` chords are pane operations, not platform
    // shortcuts. Scroll ops respect `readOnly` like the wheel path;
    // selection ops are view state like pointer selection, which is
    // not gated. `send_text` bindings deliver their payload through
    // the same `emit` path as encoded keys — exactly once.
    const match = matchKeybindStroke(
      input.key,
      {
        meta: input.metaKey,
        ctrl: input.ctrlKey,
        alt: input.altKey,
        shift: input.shiftKey,
      },
      "terminal",
      "electron",
      this.isMac ? "macos" : "other",
    );
    if (match) {
      const send = match.binding.send?.text;
      if (send !== undefined) {
        this.emit(new TextEncoder().encode(send), effects);
        effects.push({ type: "prevent_default" });
        return ok(effects, undefined);
      }
      const chord = this.chordForMatch(match);
      if (chord) {
        const scrollOp =
          chord.type === "scroll_page" ||
          chord.type === "scroll_viewport_top" ||
          chord.type === "scroll_viewport_bottom" ||
          chord.type === "scroll_to_selection";
        // `paste_selection` writes to the pane — gated like the wheel
        // path; an empty selection slot stays consumed (Ghostty's
        // UNAVAILABLE read never falls through to the encoder)
        const paneOp = scrollOp || chord.type === "paste_selection";
        if (!(paneOp && this.readOnly)) {
          let consumed = true;
          switch (chord.type) {
            case "scroll_page":
              effects.push(...this.scrollPage(chord.up).effects);
              break;
            case "scroll_viewport_top":
              effects.push(...this.scrollViewportTop().effects);
              break;
            case "scroll_viewport_bottom":
              effects.push(...this.scrollViewportBottom().effects);
              break;
            case "select_all":
              effects.push(...this.selectAll().effects);
              break;
            case "scroll_to_selection": {
              const r = this.scrollToSelection();
              consumed = r.value === true;
              effects.push(...r.effects);
              break;
            }
            case "adjust_selection": {
              const r = this.adjustSelection(chord.direction);
              consumed = r.value === true;
              effects.push(...r.effects);
              break;
            }
            case "paste_selection":
              effects.push({ type: "selection_paste" });
              break;
            case "write_file":
              this.writeFileDump(chord.loc, effects);
              break;
            case "search_selection": {
              // Ghostty `search_selection` (Surface.zig:5070): resolve
              // the selection text and hand it to the host as a
              // `start_search{needle}`; no selection → `return false`
              // fall-through like `performable`
              const sel = this.selection;
              const text = sel ? this.selectionText(sel, effects) : "";
              if (!text) {
                consumed = false;
              } else {
                effects.push({ type: "search_selection", text });
              }
              break;
            }
            case "navigate_search": {
              // Ghostty `navigate_search` (Surface.zig:5148): only runs
              // while a search is active, else `return false`
              if (!this.searchActive) {
                consumed = false;
              } else {
                effects.push(...this.searchStep(chord.toward).effects);
              }
              break;
            }
            case "end_search": {
              // Ghostty `end_search` (Surface.zig:5083): `performed` is
              // `self.search != null` — inactive searches fall through
              if (!this.searchActive) {
                consumed = false;
              } else {
                this.searchActive = false;
                effects.push({ type: "end_search" });
              }
              break;
            }
          }
          if (consumed) {
            effects.push({ type: "prevent_default" });
            return ok(effects, undefined);
          }
          // gated chord could not run — Ghostty `performable`
          // fall-through: encode the key to the pane normally
        }
      }
    }
    // the platform's own shortcuts (copy, paste, reload, devtools) are not the pane's
    if (input.metaKey && !input.ctrlKey && !input.altKey) return ok(effects, undefined);
    if (
      bypassesKeyEncoder(
        {
          key: input.key,
          keyCode: input.keyCode,
          isComposing: input.isComposing,
          ctrlKey: input.ctrlKey,
          metaKey: input.metaKey,
          altKey: input.altKey,
        },
        () => this.reportsAllKeys(effects),
      )
    ) {
      return ok(effects, undefined);
    }
    const action = input.repeat ? "repeat" : "press";
    const event = {
      code: input.code,
      key: input.key,
      shiftKey: input.shiftKey,
      ctrlKey: input.ctrlKey,
      altKey: input.altKey,
      metaKey: input.metaKey,
    } as unknown as KeyboardEvent;
    const key = engineKeyFor(event, action);
    if (key && this.session.hasKey(key.key)) {
      if (action === "press") this.pressed.add(input.code);
      effects.push({ type: "prevent_default" });
      try {
        const bytes = this.session.encodeKey(key as EngineKey);
        this.emit(bytes, effects);
      } catch (error) {
        this.fail(error, effects);
      }
      return ok(effects, undefined);
    }
    // a key the map does not name but that writes a character is text
    if (key === null && input.key.length === 1 && !input.ctrlKey && !input.metaKey) {
      effects.push({ type: "prevent_default" });
      try {
        const bytes = this.session.inputText(input.key);
        this.emit(bytes, effects);
      } catch (error) {
        this.fail(error, effects);
      }
    }
    return ok(effects, undefined);
  }

  keyUp(input: KeyInput): CoreResult {
    const effects: SurfaceEffect[] = [];
    if (!this.pressed.delete(input.code)) return ok(effects, undefined);
    const event = {
      code: input.code,
      key: input.key,
      shiftKey: input.shiftKey,
      ctrlKey: input.ctrlKey,
      altKey: input.altKey,
      metaKey: input.metaKey,
    } as unknown as KeyboardEvent;
    const key = engineKeyFor(event, "release");
    if (!key || !this.session.hasKey(key.key)) return ok(effects, undefined);
    try {
      const bytes = this.session.encodeKey(key as EngineKey);
      this.emit(bytes, effects);
    } catch (error) {
      this.fail(error, effects);
    }
    return ok(effects, undefined);
  }

  paste(text: string): CoreResult {
    const effects: SurfaceEffect[] = [];
    if (this.readOnly || !text) return ok(effects, undefined);
    if (this.callbacks.onPasteText) {
      this.callbacks.onPasteText(text);
      return ok(effects, undefined);
    }
    try {
      const bytes = this.session.encodePaste(text);
      this.emit(bytes, effects);
    } catch (error) {
      this.fail(error, effects);
    }
    return ok(effects, undefined);
  }

  // ---- pointer -------------------------------------------------------------------

  pointerDown(input: PointerInput, rect: SurfaceRect): CoreResult {
    const effects: SurfaceEffect[] = [];
    if (input.button !== 0 && input.button !== 1 && input.button !== 2) {
      return ok(effects, undefined);
    }
    // a new gesture flushes a still-settling commit from the previous one
    // (issue #639) — the old selection's text is already final
    if (this.drag?.settle) this.finishCommitSettle(effects);
    this.hoverPoint = null;
    this.pendingDragMotion = null;
    effects.push({ type: "focus" });
    const toMouse = pointerDragKind(input.shiftKey, this.mouseReporting(effects)) === "mouse";
    // Replace, never restore, the old range on a fresh local press.
    if (
      this.scrollSuppressed && !this.pendingScroll && this.selection &&
      input.button === 0 && !toMouse && this.cellAtClientPoint(input.clientX, input.clientY, rect).value
    ) {
      this.invalidateSelection(effects);
      this.scrollProbes.clear();
      this.clearScrollSuppressed(effects);
      this.captureScrollProbes(effects);
    }
    const cell = this.cellAt(input.clientX, input.clientY, rect, effects);
    if (!cell) return ok(effects, undefined);
    const button =
      input.button === 0 ? "left" : input.button === 1 ? "middle" : "right";
    // middle-click `primary-paste` — Ghostty's default
    // `middle_click_action` pastes the selection clipboard on every
    // middle press as a side effect; the click itself still follows
    // normal button handling below (issue #1275)
    if (button === "middle" && !this.readOnly) {
      effects.push({ type: "selection_paste" });
    }
    this.drag = {
      kind: toMouse ? "mouse" : "select",
      anchor: cell,
      moved: false,
      button,
      scrolled: false,
      downVersion: this.viewportVersion,
      settle: null,
    };
    if (!toMouse) {
      const m = this.metrics;
      if (m) {
        this.drag.pointer = {
          col: (input.clientX - rect.left) / m.cellW,
          row: (input.clientY - rect.top) / m.cellH,
        };
        this.drag.edge = null;
      }
      // a new gesture replaces any painted selection: offer the old range
      // a fade-out — its history coordinates still name the same content
      const replaced = this.paintedSelection();
      this.selection = { start: cell, end: cell };
      this.selectionHead = cell;
      effects.push({ type: "render_set_selection", range: null });
      if (replaced) {
        effects.push({ type: "render_selection_fx", kind: "clear", range: replaced });
      }
    }
    const mods = SurfaceCore.modsOf(input);
    if (toMouse) {
      this.sendStructuredMouse("press", button, cell, mods, effects);
    } else if (this.callbacks.onMouse && !input.shiftKey && this.paneMouseCapture !== false) {
      this.drag.reported = true;
      this.sendStructuredMouse("press", button, cell, mods, effects);
    }
    effects.push({ type: "pointer_capture" });
    return ok(effects, undefined);
  }

  pointerMove(input: PointerInput, rect: SurfaceRect): CoreResult {
    const effects: SurfaceEffect[] = [];
    // pointer travel after release ends the deferred commit early — the
    // gesture is over, so this move is plain hover (issue #639)
    if (this.drag?.settle) this.finishCommitSettle(effects);
    const drag = this.drag;
    if (!drag) {
      const mods: EngineMods = {};
      if (input.shiftKey) mods.shift = true;
      if (input.ctrlKey) mods.ctrl = true;
      if (input.altKey) mods.alt = true;
      this.queueHoverMotion(input.clientX, input.clientY, rect, mods, effects);
      return ok(effects, undefined);
    }
    this.hoverPoint = null;
    if (drag.kind === "mouse") {
      const cell = this.cellAt(input.clientX, input.clientY, rect, effects);
      if (!cell) return ok(effects, undefined);
      drag.moved = true;
      const mods = SurfaceCore.modsOf(input);
      if (drag.button) {
        this.pendingDragMotion = { button: drag.button, point: cell, mods };
        this.schedule(effects);
      }
      return ok(effects, undefined);
    }
    // select drag: the pointer may leave the grid — track it in cell units
    // (floats, so edge distance still scales the scroll speed) and refresh
    // the edge auto-scroll state (issue #433)
    drag.moved = true;
    const m = this.metrics;
    if (m) {
      drag.pointer = {
        col: (input.clientX - rect.left) / m.cellW,
        row: (input.clientY - rect.top) / m.cellH,
      };
      this.updateEdgeScroll(drag, m);
    }
    const mods = SurfaceCore.modsOf(input);
    if (this.callbacks.onMouse && drag.reported && drag.button) {
      const cell = this.cellAt(input.clientX, input.clientY, rect, effects);
      if (cell) {
        this.pendingDragMotion = { button: drag.button, point: cell, mods };
      }
    }
    // the gesture anchor is fixed at pointer-down in engine history
    // coordinates; the moving end is re-derived from the pointer so it
    // tracks whatever content scrolls under it (issues #427/#433/#436)
    const end = this.dragEndCell(drag, effects);
    if (end) {
      const range = ordered(drag.anchor, end);
      const wasPainted = this.paintedSelection() !== null;
      this.selection = range;
      this.selectionHead = end;
      this.cacheSelectionRows(range, effects);
      this.captureScrollProbes(effects);
      const empty = rangeEmpty(range);
      effects.push({ type: "render_set_selection", range: empty ? null : range });
      // the drag's first non-empty range — and any re-grow after a
      // reverse drag emptied it — gets the enter response (issue #441)
      if (!wasPainted && !empty) {
        effects.push({ type: "render_selection_fx", kind: "enter" });
      }
    }
    this.schedule(effects);
    return ok(effects, undefined);
  }

  pointerUp(input: PointerInput & { at: number }, rect: SurfaceRect): CoreResult {
    const effects: SurfaceEffect[] = [];
    const drag = this.drag;
    if (!drag) return ok(effects, undefined);
    this.flushDragMotion(effects);
    const cell = this.cellAt(input.clientX, input.clientY, rect, effects) ?? drag.anchor;
    const mods = SurfaceCore.modsOf(input);
    if (drag.kind === "mouse") {
      this.drag = null;
      if (drag.button) {
        this.sendStructuredMouse("release", drag.button, cell, mods, effects);
      }
      return ok(effects, undefined);
    }
    if (this.callbacks.onMouse && drag.reported && drag.button) {
      this.sendStructuredMouse("release", drag.button, cell, mods, effects);
    }
    // a second or third quick click widens the selection to word/line
    const now = input.at;
    const count = now - this.lastClick.at < DOUBLE_CLICK_MS ? this.lastClick.count + 1 : 1;
    this.lastClick = { at: now, count: count > 3 ? 1 : count };
    if (!drag.moved && count >= 2 && this.metrics) {
      const point = { x: Math.min(cell.x, this.metrics.cols - 1), y: cell.y };
      // `wordAt`/`lineAt` answer in engine kept rows; the pointer cell is
      // logical, so map through the viewport on the snapshot stream and
      // translate the widened range back (issue #1636)
      const engineY = this.engineRowForLogical(point.y, effects);
      const widened =
        engineY === null
          ? null
          : this.trySession(effects, () =>
              count === 2
                ? this.session.wordAt({ x: point.x, y: engineY })
                : this.session.lineAt({ x: point.x, y: engineY }),
            );
      if (widened) {
        const range: ScreenRange = {
          start: {
            x: widened.start.x,
            y: this.logicalRowForEngine(widened.start.y, effects),
          },
          end: { x: widened.end.x, y: this.logicalRowForEngine(widened.end.y, effects) },
        };
        this.drag = null;
        this.selection = range;
        this.selectionHead = range.end;
        this.cacheSelectionRows(range, effects);
        this.captureScrollProbes(effects);
        effects.push({ type: "render_set_selection", range });
        const text = this.selectionText(range, effects);
        effects.push({ type: "selection_change", text: text || null });
        if (text) {
          effects.push({ type: "selection_commit", text });
          effects.push({ type: "render_selection_fx", kind: "commit" });
        }
        this.schedule(effects);
        return ok(effects, undefined);
      }
    }
    // Release during a scroll flush (issue #639): the drag emitted
    // scroll_requests or the viewport moved mid-gesture, so in-flight
    // `pane.scroll` replies/`pane.scroll_changed` events may still be
    // landing. Keep the drag's end-tracking alive — edge auto-scroll
    // stops — and defer the commit until the viewport goes quiet; the
    // stored range then covers exactly the rows the user saw selected.
    if (
      drag.moved &&
      drag.pointer &&
      (drag.scrolled || this.viewportVersion !== drag.downVersion)
    ) {
      drag.edge = null;
      drag.settle = { quiet: 0, ticks: 0, lastVersion: this.viewportVersion };
      this.schedule(effects);
      return ok(effects, undefined);
    }
    this.drag = null;
    if (this.selection) {
      const empty =
        this.selection.start.x === this.selection.end.x &&
        this.selection.start.y === this.selection.end.y;
      if (empty) {
        this.selection = null;
        this.selectionHead = null;
        effects.push({ type: "render_set_selection", range: null });
        effects.push({ type: "selection_change", text: null });
      } else {
        const text = this.selectionText(this.selection, effects);
        effects.push({ type: "selection_change", text: text || null });
        if (text) {
          effects.push({ type: "selection_commit", text });
          effects.push({ type: "render_selection_fx", kind: "commit" });
        }
      }
    }
    this.schedule(effects);
    return ok(effects, undefined);
  }

  pointerCancel(): CoreResult {
    const effects: SurfaceEffect[] = [];
    // a cancel during the post-release settle still commits — the
    // selection was already finished by the earlier pointer-up (issue #639)
    if (this.drag?.settle) this.finishCommitSettle(effects);
    this.drag = null;
    this.hoverPoint = null;
    this.pendingDragMotion = null;
    return ok(effects, undefined);
  }

  pointerLeave(): CoreResult {
    this.hoverPoint = null;
    return nofx(undefined);
  }

  private sendMouse(
    action: EngineMouse["action"],
    button: EngineMouse["button"],
    cell: ScreenPoint,
    mods: number,
    effects: SurfaceEffect[],
  ): void {
    if (this.scrollSuppressed) return;
    if (!this.metrics) return;
    const top = this.effectiveViewportTop(effects);
    if (top === undefined) return;
    const target = mouseReportCell(cell, top, this.metrics.cols, this.metrics.rows);
    if (!target) return;
    const mouseMods: EngineMods = {};
    if (mods & 1) mouseMods.shift = true;
    if (mods & 2) mouseMods.alt = true;
    if (mods & 4) mouseMods.ctrl = true;
    const mouse: EngineMouse = {
      action,
      button,
      col: target.col,
      row: target.row,
      mods: mouseMods,
    };
    try {
      const bytes = this.session.encodeMouse(mouse);
      this.emit(bytes, effects);
    } catch (error) {
      this.fail(error, effects);
    }
  }

  // ---- wheel ----------------------------------------------------------------------

  wheel(input: WheelInput, rect: SurfaceRect): CoreResult {
    const effects: SurfaceEffect[] = [];
    if (this.readOnly) return ok(effects, undefined);
    const modes = this.trySession(effects, () => this.session.modes());
    if (modes === undefined) return ok(effects, undefined);
    if (modes.mouse !== "none") {
      // a program that took the mouse gets the wheel as button reports
      const cell = this.cellAt(input.clientX, input.clientY, rect, effects);
      const button = wheelButton(input.deltaX, input.deltaY);
      if (cell && button) {
        this.sendMouse("press", button, cell, SurfaceCore.modsOf(input), effects);
        this.sendMouse("release", button, cell, SurfaceCore.modsOf(input), effects);
      }
      return ok(effects, undefined);
    }
    if (this.callbacks.onWheel) {
      const cell = this.cellAt(input.clientX, input.clientY, rect, effects);
      const target = cell ? this.attachCell(cell, effects) : null;
      const lines =
        Math.max(1, Math.round(Math.abs(input.deltaY) / WHEEL_PIXELS_PER_LINE)) *
        Math.sign(input.deltaY);
      effects.push({
        type: "wheel",
        direction: lines > 0 ? "down" : "up",
        lines: Math.abs(lines),
        ...(target ?? {}),
        modifiers: SurfaceCore.modsOf(input),
      });
      return ok(effects, undefined);
    }
    const history = this.session.history();
    if (history.scrollback <= 0) return ok(effects, undefined);
    const lines =
      Math.max(1, Math.round(Math.abs(input.deltaY) / WHEEL_PIXELS_PER_LINE)) *
      Math.sign(input.deltaY);
    return this.scrollBy(-lines);
  }
}
