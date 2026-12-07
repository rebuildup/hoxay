/**
 * Appearance state for hoxay (issue #35).
 *
 * Modes: "ghostty" syncs colors from the user's Ghostty configuration
 * (resolved in the main process), "system" follows the OS light/dark
 * setting, "dark"/"light" are manual overrides. Ghostty colors are mapped
 * onto T3 semantic tokens (see the [data-appearance="ghostty"] block in
 * index.css) — they never replace the token layer itself, so component
 * hierarchy and contrast rules still come from the T3 theme.
 */
import type { GhosttyThemeColors } from "../ghostty/part01/colors.ts";

export type AppearanceMode = "ghostty" | "system" | "dark" | "light";

export type GhosttyBackgroundImagePosition =
  | "top-left" | "top-center" | "top-right"
  | "center-left" | "center" | "center-right"
  | "bottom-left" | "bottom-center" | "bottom-right";

export type GhosttyBackgroundImageFit = "contain" | "cover" | "stretch" | "none";

export interface GhosttyBackgroundImage {
  path: string;
  opacity?: number;
  position?: GhosttyBackgroundImagePosition;
  fit?: GhosttyBackgroundImageFit;
  repeat?: boolean;
}

export interface GhosttyPalette {
  background?: string;
  foreground?: string;
  palette: (string | undefined)[];
  cursorColor?: string;
  cursorText?: string;
  selectionBackground?: string;
  selectionForeground?: string;
  backgroundOpacity?: number;
  backgroundImage?: GhosttyBackgroundImage;
  themeName: string | null;
  mode: "dark" | "light";
}

interface GhosttyBridge {
  ghosttyTheme(): Promise<GhosttyPalette | null>;
  onGhosttyTheme(listener: (palette: GhosttyPalette | null) => void): () => void;
  ghosttyImage?(filePath: string): Promise<string | null>;
}

const STORAGE_KEY = "herdr-t3:appearance";
const MODES: AppearanceMode[] = ["ghostty", "system", "dark", "light"];

let mode: AppearanceMode = loadMode();
let ghosttyPalette: GhosttyPalette | null = null;
const listeners = new Set<() => void>();
const terminalListeners = new Set<() => void>();
let mediaQuery: MediaQueryList | null = null;
let started = false;

function loadMode(): AppearanceMode {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw && (MODES as string[]).includes(raw)) return raw as AppearanceMode;
  } catch {
    /* storage unavailable */
  }
  return "system";
}

function systemDark(): boolean {
  return mediaQuery?.matches ?? true;
}

function resolveDark(): boolean {
  if (mode === "dark") return true;
  if (mode === "light") return false;
  if (mode === "ghostty" && ghosttyPalette) return ghosttyPalette.mode === "dark";
  return systemDark();
}

function notify(): void {
  for (const fn of listeners) fn();
  for (const fn of terminalListeners) fn();
}

function apply(): void {
  const root = document.documentElement;
  root.classList.toggle("dark", resolveDark());
  root.classList.toggle("light", !resolveDark());
  const ghosttyActive = mode === "ghostty" && ghosttyPalette !== null;
  if (ghosttyActive && ghosttyPalette) {
    root.dataset.appearance = "ghostty";
    const p = ghosttyPalette;
    const accent = p.palette[12] ?? p.palette[4] ?? p.foreground;
    const set = (name: string, value: string | undefined) => {
      if (value) root.style.setProperty(name, value);
      else root.style.removeProperty(name);
    };
    set("--ghostty-bg", p.background ?? (resolveDark() ? "#000000" : "#fafafa"));
    set("--ghostty-fg", p.foreground ?? (resolveDark() ? "#f4f4f5" : "#18181b"));
    set("--ghostty-accent", accent ?? p.foreground);
    set("--ghostty-selection", p.selectionBackground);
    set("--ghostty-selection-fg", p.selectionForeground);
    set("--ghostty-cursor", p.cursorColor);
  } else {
    delete root.dataset.appearance;
    for (const name of [
      "--ghostty-bg",
      "--ghostty-fg",
      "--ghostty-accent",
      "--ghostty-selection",
      "--ghostty-selection-fg",
      "--ghostty-cursor",
    ]) {
      root.style.removeProperty(name);
    }
  }
}

export function getAppearanceMode(): AppearanceMode {
  return mode;
}

export function isGhosttyActive(): boolean {
  return mode === "ghostty" && ghosttyPalette !== null;
}

export function getGhosttyThemeName(): string | null {
  return ghosttyPalette?.themeName ?? null;
}

export function setAppearanceMode(next: AppearanceMode): void {
  mode = next;
  try {
    localStorage.setItem(STORAGE_KEY, next);
  } catch {
    /* storage unavailable */
  }
  apply();
  notify();
}

export function onAppearanceChange(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

const ANSI_KEYS = [
  "black",
  "red",
  "green",
  "yellow",
  "blue",
  "magenta",
  "cyan",
  "white",
  "brightBlack",
  "brightRed",
  "brightGreen",
  "brightYellow",
  "brightBlue",
  "brightMagenta",
  "brightCyan",
  "brightWhite",
] as const;

/**
 * Terminal colour theme as a flat record. Returns null when Ghostty sync is
 * not active so callers keep the token-derived default theme.
 */
export function getTerminalTheme(): Record<string, string> | null {
  if (!isGhosttyActive() || !ghosttyPalette) return null;
  const p = ghosttyPalette;
  const theme: Record<string, string> = {};
  if (p.background) theme.background = p.background;
  if (p.foreground) theme.foreground = p.foreground;
  theme.cursor = p.cursorColor ?? p.foreground ?? "";
  if (p.cursorText) theme.cursorAccent = p.cursorText;
  if (p.selectionBackground) theme.selectionBackground = p.selectionBackground;
  if (p.selectionForeground) theme.selectionForeground = p.selectionForeground;
  p.palette.forEach((color, i) => {
    const key = ANSI_KEYS[i];
    if (color && key) theme[key] = color;
  });
  return theme;
}

export function onTerminalThemeChange(listener: () => void): () => void {
  terminalListeners.add(listener);
  return () => terminalListeners.delete(listener);
}

/** the 16 ANSI slots when Ghostty sync is off: the palette xterm.js defaulted to */
const FALLBACK_ANSI = [
  "#2e3436", "#cc0000", "#4e9a06", "#c4a000",
  "#3465a4", "#75507b", "#06989a", "#d3d7cf",
  "#555753", "#ef2929", "#8ae234", "#fce94f",
  "#729fcf", "#ad7fa8", "#34e2e2", "#eeeeec",
] as const;

/**
 * The same xterm.js hues re-leveled for a light terminal background
 * (issue #480): the default palette's bright slots (`#fce94f`,
 * `#8ae234`, `#34e2e2`, `#eeeeec`) and even normal `yellow`/`white`
 * drop to ~1.2–2.8:1 on white, which made PowerShell's yellow prompt
 * text nearly invisible in the Windows light captures. Every slot
 * keeps its hue family but is darkened to ≥ ~3.5:1 on `#ffffff`.
 */
const FALLBACK_ANSI_LIGHT = [
  "#2e3436", "#cc0000", "#4e9a06", "#a08000",
  "#3465a4", "#75507b", "#06989a", "#767676",
  "#888a85", "#ef2929", "#3e7c00", "#967000",
  "#4a7ab5", "#8a5a91", "#0a7d7d", "#555753",
] as const;

let colorProbe: HTMLElement | null = null;

/** a theme token resolved to a concrete CSS colour (custom properties stay unresolved in getPropertyValue) */
function resolvedColor(name: string): string {
  if (typeof document === "undefined") return "";
  colorProbe ??= (() => {
    const el = document.createElement("span");
    el.style.display = "none";
    document.body.append(el);
    return el;
  })();
  colorProbe.style.color = `var(${name})`;
  return getComputedStyle(colorProbe).color;
}

/**
 * The colours the libghostty surface draws and encodes with: the Ghostty-synced
 * palette when appearance sync is on, the token-derived terminal colours
 * otherwise. Any CSS colour form is fine — the engine resolves it through a
 * canvas probe (src/lib/ghostty/part01/colors.ts).
 */
export function getTerminalSurfaceColors(): GhosttyThemeColors {
  const theme = getTerminalTheme();
  // Light surfaces get the re-leveled palette: the xterm.js defaults are
  // dark-background colors and wash out on the light terminal background.
  const fallback = resolveDark() ? FALLBACK_ANSI : FALLBACK_ANSI_LIGHT;
  const ansi = ANSI_KEYS.map((key, i): string => theme?.[key] ?? fallback[i] ?? "#000000");
  return {
    foreground: theme?.foreground || resolvedColor("--terminal-foreground"),
    background: theme?.background || resolvedColor("--terminal-background"),
    cursor: theme?.cursor || resolvedColor("--terminal-cursor"),
    // `cursor-text` is render-only (issue #382): the engine never sees it.
    cursorText: theme?.cursorAccent || undefined,
    ansi,
  };
}

/**
 * The terminal's window-background alpha and image from the Ghostty config
 * (issue #108). Only populated while Ghostty appearance sync is active;
 * `image` is null when no `background-image` is configured or the sync
 * bridge cannot serve files (plain browser dev).
 */
export function getTerminalBackground(): {
  opacity: number;
  image: GhosttyBackgroundImage | null;
} {
  if (!isGhosttyActive() || !ghosttyPalette) return { opacity: 1, image: null };
  const p = ghosttyPalette;
  return {
    opacity: p.backgroundOpacity ?? 1,
    image: p.backgroundImage ?? null,
  };
}

const backgroundImageCache = new Map<string, Promise<string | null>>();

/**
 * Resolve a configured `background-image` path to a loadable URL (a data
 * URL served by the Electron main process). Cached per path; resolves null
 * when the bridge is absent or the file cannot be served, in which case the
 * terminal draws the plain background color.
 */
export function loadTerminalBackgroundImage(path: string): Promise<string | null> {
  const bridge = (globalThis as { herdrT3?: GhosttyBridge }).herdrT3;
  if (!bridge?.ghosttyImage) return Promise.resolve(null);
  let pending = backgroundImageCache.get(path);
  if (!pending) {
    pending = bridge.ghosttyImage(path).catch(() => null);
    backgroundImageCache.set(path, pending);
  }
  return pending;
}

/**
 * Wire the bridge and OS appearance once. Safe to call from React effects;
 * subsequent calls are no-ops.
 */
export function initAppearance(): void {
  if (started || typeof window === "undefined") return;
  started = true;
  mediaQuery = window.matchMedia("(prefers-color-scheme: dark)");
  mediaQuery.addEventListener("change", () => {
    apply();
    notify();
  });

  const bridge = (globalThis as { herdrT3?: GhosttyBridge }).herdrT3;
  if (!bridge?.ghosttyTheme) {
    apply();
    return;
  }
  void bridge.ghosttyTheme().then((palette) => {
    ghosttyPalette = palette;
    apply();
    notify();
  });
  bridge.onGhosttyTheme((palette) => {
    ghosttyPalette = palette;
    apply();
    notify();
  });
  apply();
}
