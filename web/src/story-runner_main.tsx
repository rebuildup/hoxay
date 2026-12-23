/**
 * Web story runner mount (issue #912, program #908).
 *
 * Renders one manifest case of real product components at
 * story.html?story=<id>&case=<id>&theme=<dark|light> and exposes
 * window.__storyRunner for the CDP driver: observe() returns rendered
 * text + semantic nodes + bounds; act() delivers semantic actions.
 * This file is harness plumbing only — it never re-implements product UI.
 */
import { StrictMode, createElement, useEffect, useState } from "react";
import type * as React from "react";
import { createRoot } from "react-dom/client";

import "~/index.css";

type ManifestNode = {
  text?: string;
  layout?: "row" | "column";
  gap?: string;
  align?: string;
  component?: string;
  props?: Record<string, unknown>;
  children?: ManifestNode[];
};

type StoryManifest = {
  id: string;
  cases: { id: string; root?: ManifestNode; actions?: unknown[] }[];
};

const manifests = import.meta.glob("../../quality/harness/story/stories/**/*.json", {
  eager: true,
  import: "default",
}) as Record<string, StoryManifest>;
const componentModules = import.meta.glob("/src/**/*.{ts,tsx}");

const GAP: Record<string, string> = {
  none: "gap-0",
  xs: "gap-1",
  sm: "gap-2",
  md: "gap-4",
  lg: "gap-6",
  xl: "gap-8",
};
const ALIGN: Record<string, string> = {
  start: "items-start",
  center: "items-center",
  end: "items-end",
  baseline: "items-baseline",
};

const resolvedModules = new Map<string, Record<string, unknown>>();

async function preloadModule(path: string): Promise<void> {
  if (resolvedModules.has(path)) return;
  const loader = componentModules[`/${path}`];
  if (!loader) throw new Error(`no module for ${path}`);
  resolvedModules.set(path, (await loader()) as Record<string, unknown>);
}

function collectRefs(node: ManifestNode | undefined, out: Set<string>): void {
  if (!node) return;
  if (node.component) out.add(node.component);
  for (const c of node.children ?? []) collectRefs(c, out);
}

async function preloadComponents(root: ManifestNode | undefined): Promise<void> {
  const refs = new Set<string>();
  collectRefs(root, refs);
  const paths = new Set([...refs].map((r) => r.split("#")[0]!));
  await Promise.all([...paths].map(preloadModule));
}

function resolveSync(ref: string): React.ComponentType<Record<string, unknown>> | null {
  const [path, name] = ref.split("#");
  const comp = resolvedModules.get(path ?? "")?.[name ?? ""];
  if (typeof comp !== "function" && typeof comp !== "object") return null;
  return comp as React.ComponentType<Record<string, unknown>>;
}

function renderNode(node: ManifestNode, key: number): React.ReactNode {
  if (node.text !== undefined) return node.text;
  const kids = (node.children ?? []).map((c, i) => renderNode(c, i));
  if (node.layout) {
    return (
      <div
        key={key}
        className={`flex ${node.layout === "row" ? "flex-row" : "flex-col"} ${GAP[node.gap ?? "md"] ?? ""} ${ALIGN[node.align ?? "start"] ?? ""}`}
      >
        {kids}
      </div>
    );
  }
  // Render the real component element — NOT a wrapper — so compound
  // components (Alert's data-slot child classification, Dialog
  // composition, ...) see true child types exactly like app code.
  const Comp = resolveSync(node.component!);
  if (!Comp) return <div key={key} data-story-error={`unresolved ${node.component}`} />;
  return createElement(Comp, { key, ...(node.props ?? {}) }, ...kids);
}

function params(): { story: string | undefined; kase: string | undefined; theme: string | undefined } {
  const q = new URLSearchParams(location.search);
  return { story: q.get("story") ?? undefined, kase: q.get("case") ?? undefined, theme: q.get("theme") ?? undefined };
}

const ROLE_MAP: [RegExp, string][] = [
  [/^button$/i, "button"],
  [/^a$/i, "link"],
  [/^(input|textarea)$/i, "textbox"],
  [/^select$/i, "combobox"],
  [/^h[1-6]$/i, "heading"],
  [/^img$/i, "img"],
  [/^nav$/i, "navigation"],
  [/^ul|ol$/i, "list"],
  [/^li$/i, "listitem"],
  [/^dialog$/i, "dialog"],
  [/^table$/i, "table"],
  [/^summary$/i, "button"],
];

function roleOf(el: Element): string {
  const explicit = el.getAttribute("role");
  if (explicit) return explicit;
  const tag = el.tagName.toLowerCase();
  for (const [re, role] of ROLE_MAP) if (re.test(tag)) return role;
  return tag;
}

function labelOf(el: Element): string {
  const aria = el.getAttribute("aria-label");
  if (aria) return aria.trim();
  const by = el.getAttribute("aria-labelledby");
  if (by) {
    const t = by
      .split(/\s+/)
      .map((id) => document.getElementById(id)?.textContent ?? "")
      .join(" ")
      .trim();
    if (t) return t;
  }
  const text = (el.textContent ?? "").trim();
  if (text) return text.slice(0, 120);
  return (
    el.getAttribute("placeholder") ??
    el.getAttribute("title") ??
    el.getAttribute("alt") ??
    ""
  );
}

interface ObservedNode {
  role: string;
  label: string;
  bounds: { x: number; y: number; w: number; h: number };
}

/**
 * Pause infinite animations (spinners, shimmer, pulse) at t=0 before
 * measuring. `getBoundingClientRect` on a rotated element returns the
 * axis-aligned bbox of the *transformed* box, so a spinning icon reports
 * ~1.4× its layout size at a random phase — geometry evidence must
 * compare layout boxes. Finite transitions are left alone so
 * enter/exit end states still render.
 */
function freezeInfiniteAnimations() {
  for (const a of document.getAnimations?.() ?? []) {
    const timing = a.effect?.getComputedTiming?.() ?? a.effect?.getTiming?.();
    if (timing?.iterations === Infinity) {
      a.pause();
      a.currentTime = 0;
    }
  }
}

/**
 * Freeze infinite animations, then let finite ones (enter/exit
 * transitions, e.g. the 500ms toast slide) run to completion so bounds
 * and pixels capture the settled state instead of a random mid-flight
 * phase. Bounded wait keeps stalled animations from hanging observe().
 */
async function settleAnimations() {
  freezeInfiniteAnimations();
  const pending = (document.getAnimations?.() ?? []).filter(
    (a) =>
      a.playState === "running" &&
      (a.effect?.getComputedTiming?.() ?? a.effect?.getTiming?.())?.iterations !==
        Infinity,
  );
  if (pending.length === 0) return;
  await Promise.race([
    Promise.allSettled(pending.map((a) => a.finished)),
    new Promise((r) => setTimeout(r, 900)),
  ]);
}

function collect(root: HTMLElement): { text: string; nodes: ObservedNode[] } {
  const nodes: ObservedNode[] = [];
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
  let el = walker.nextNode() as Element | null;
  while (el) {
    const r = el.getBoundingClientRect();
    if (r.width > 0 || r.height > 0) {
      nodes.push({
        role: roleOf(el),
        label: labelOf(el),
        bounds: { x: r.x, y: r.y, w: r.width, h: r.height },
      });
    }
    el = walker.nextNode() as Element | null;
  }
  return { text: root.innerText ?? "", nodes };
}

function findMatches(match: { role?: string; label?: string; text?: string }): Element[] {
  const root = document.body;
  const out: Element[] = [];
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
  let el = walker.nextNode() as Element | null;
  while (el) {
    const r = el.getBoundingClientRect();
    if (r.width > 0 || r.height > 0) {
      const role = roleOf(el);
      const label = labelOf(el);
      const text = (el.textContent ?? "");
      const okRole = !match.role || role === match.role;
      // Action/fault targeting: a non-empty target label must match a
      // non-empty node label — otherwise every unlabeled surrogate
      // ("" is a substring of everything) shadows the real control.
      const okLabel =
        match.label === undefined ||
        match.label === "" ||
        (label !== "" &&
          (label === match.label ||
            label.includes(match.label) ||
            match.label.includes(label)));
      const okText = !match.text || text.includes(match.text);
      if (okRole && okLabel && okText) out.push(el);
    }
    el = walker.nextNode() as Element | null;
  }
  return out;
}

function act(
  action: string,
  target: { role?: string; label?: string; text?: string } | undefined,
  actionParams: Record<string, unknown> | undefined,
): { ok: boolean; matched: number } {
  const els = target ? findMatches(target) : [];
  const el = els[0] as HTMLElement | undefined;
  switch (action) {
    case "click":
      if (!el) return { ok: false, matched: 0 };
      el.click();
      return { ok: true, matched: els.length };
    case "hover":
      if (!el) return { ok: false, matched: 0 };
      for (const t of ["pointerover", "mouseover", "mouseenter"]) {
        el.dispatchEvent(new MouseEvent(t, { bubbles: true }));
      }
      return { ok: true, matched: els.length };
    case "type": {
      if (!el) return { ok: false, matched: 0 };
      el.focus();
      const text = String(actionParams?.text ?? "");
      if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) {
        const proto = el instanceof HTMLInputElement ? HTMLInputElement.prototype : HTMLTextAreaElement.prototype;
        const setter = Object.getOwnPropertyDescriptor(proto, "value")!.set!;
        setter.call(el, text);
        el.dispatchEvent(new Event("input", { bubbles: true }));
        el.dispatchEvent(new Event("change", { bubbles: true }));
      } else {
        document.execCommand?.("insertText", false, text);
      }
      return { ok: true, matched: els.length };
    }
    case "key": {
      const key = String(actionParams?.key ?? "");
      const ev = new KeyboardEvent("keydown", { key, bubbles: true });
      (document.activeElement ?? el ?? document.body).dispatchEvent(ev);
      (document.activeElement ?? el ?? document.body).dispatchEvent(
        new KeyboardEvent("keyup", { key, bubbles: true }),
      );
      return { ok: true, matched: els.length };
    }
    case "scroll": {
      const delta = Number(actionParams?.delta ?? actionParams?.rows ?? 0);
      if (el) el.scrollTop += delta * 16;
      else window.scrollBy(0, delta * 16);
      return { ok: true, matched: els.length };
    }
    default:
      return { ok: false, matched: 0 };
  }
}

/**
 * CSS custom properties mirrored by `../crates/ui-cpui/src/theme/tokens.rs`
 * (`tokens_json`). Values are normalized through a canvas 2D
 * `fillStyle` round-trip so the #914 Token axis compares resolved
 * sRGB (`#rrggbb` / `rgba(...)`) on both legs. `--alpha()` is a
 * Tailwind-internal function the canvas parser rejects; it is rewritten
 * to the equivalent `color-mix()` first.
 */
const TOKEN_VARS = [
  "--background",
  "--foreground",
  "--card",
  "--popover",
  "--primary",
  "--primary-foreground",
  "--secondary",
  "--secondary-foreground",
  "--muted",
  "--muted-foreground",
  "--accent",
  "--accent-foreground",
  "--destructive",
  "--destructive-foreground",
  "--error-surface",
  "--warning-surface",
  "--info",
  "--info-foreground",
  "--success",
  "--success-foreground",
  "--warning",
  "--warning-foreground",
  "--border",
  "--input",
  "--radius",
];

function cssColor(raw: string): string | null {
  // Normalize any CSS color the canvas parser accepts (oklch, oklab,
  // color(srgb ...), color-mix, --alpha-rewritten) to sRGB bytes by
  // painting one pixel and reading it back — the browser does the
  // color-space conversion, so the #914 Token axis only ever compares
  // "#rrggbb" / "rgba(r, g, b, a)".
  const canvas = document.createElement("canvas");
  canvas.width = 1;
  canvas.height = 1;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) return null;
  const trySet = (v: string): string | null => {
    ctx.clearRect(0, 0, 1, 1);
    ctx.fillStyle = "#010203";
    ctx.fillStyle = v;
    if (ctx.fillStyle === "#010203" && v !== "#010203") return null;
    ctx.clearRect(0, 0, 1, 1);
    ctx.fillRect(0, 0, 1, 1);
    const d = ctx.getImageData(0, 0, 1, 1).data;
    const r = d[0] ?? 0, g = d[1] ?? 0, b = d[2] ?? 0, a = d[3] ?? 255;
    if (a === 255) {
      return `#${[r, g, b].map((n) => n.toString(16).padStart(2, "0")).join("")}`;
    }
    return `rgba(${r}, ${g}, ${b}, ${(a / 255).toFixed(3).replace(/0+$/, "").replace(/\.$/, ".0")})`;
  };
  const direct = trySet(raw);
  if (direct) return direct;
  // --alpha(C / P%) ≡ color-mix(in srgb, C P%, transparent)
  const rewritten = raw.replace(/--alpha\((.+?)\s*\/\s*([\d.]+)%\)/g, "color-mix(in srgb, $1 $2%, transparent)");
  if (rewritten !== raw) return trySet(rewritten);
  return null;
}

function parseCssColor(v: string): [number, number, number] | null {
  const m = v.match(/^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i);
  if (m) return [parseInt(m[1]!, 16), parseInt(m[2]!, 16), parseInt(m[3]!, 16)];
  const r = v.match(/^rgba?\((\d+),\s*(\d+),\s*(\d+)/);
  if (r) return [Number(r[1]), Number(r[2]), Number(r[3])];
  return null;
}

function collectTokens(): Record<string, string> {
  const cs = getComputedStyle(document.documentElement);
  const out: Record<string, string> = {};
  for (const v of TOKEN_VARS) {
    // Canonical keys mirror crates/ui-cpui tokens_json: the Web
    // --error-surface var is the CPUI destructive_surface token.
    const key = v === "--error-surface"
      ? "destructive_surface"
      : v.slice(2).replace(/-/g, "_");
    const raw = cs.getPropertyValue(v).trim();
    if (!raw) continue;
    if (v === "--radius") {
      out[key] = raw; // length, not a color — evaluator parses rem/px
      continue;
    }
    const resolved = cssColor(raw);
    // destructive_surface / warning_surface / skeleton are derived
    // composites on the CPUI side; emit the Web source expressions
    // under the canonical keys the CPUI tokens_json uses.
    if (resolved) out[key] = resolved;
    else out[key] = `unresolved:${raw}`;
  }
  // Canonical aliases: CPUI emits destructive_surface (Web --error-surface),
  // warning_surface (--warning-surface), skeleton (muted-foreground/15).
  const mf = cs.getPropertyValue("--muted-foreground").trim();
  const mfColor = cssColor(mf);
  const mc = mfColor ? parseCssColor(mfColor) : null;
  if (mc) {
    out["skeleton"] = `rgba(${mc[0]}, ${mc[1]}, ${mc[2]}, 0.15)`;
  }
  return out;
}

function collectAssets(): { icon: number; svg: number; img: number } {
  // Portaled popups mount on document.body — count the whole page.
  const root: ParentNode = document.body;
  if (!root) return { icon: 0, svg: 0, img: 0 };
  return {
    icon: root.querySelectorAll("svg.lucide").length,
    svg: root.querySelectorAll("svg:not(.lucide)").length,
    img: root.querySelectorAll("img").length,
  };
}

/**
 * Frame-cost probe for the #914 performance axis (issue #936). Headless
 * Chrome paces BeginFrames at the display interval and Chrome ≥132 removed
 * HeadlessExperimental.beginFrame, so no unthrottled full-frame metric
 * exists. The deterministic metric is forced style+layout recalc: K
 * layout-invalidating mutations each followed by a geometry read, timed
 * as blocks and divided by K (a single recalc is far below the
 * timer's resolution, so K=300 keeps per-iteration granularity ~µs);
 * the reported value is the median of 5 block means.
 * The rAF interval is recorded as a diagnostic — it stays ~16.6ms
 * vsync-locked. CPUI's frame_ms covers the full CPU frame pipeline, so
 * the evaluator gates each leg on its own measured-baseline budget
 * rather than a cross-leg ratio.
 */
async function measureFrameMs(): Promise<{
  frame_ms: number;
  method: string;
  raf_median_ms: number;
}> {
  const root = document.getElementById("story-root");
  const invalidate = () => {
    if (!root) return;
    root.style.paddingRight = root.style.paddingRight ? "" : "1px";
    void root.offsetWidth;
    void getComputedStyle(root).color;
  };
  for (let i = 0; i < 5; i++) invalidate(); // warmup
  // Median of 5 blocks: a single mean-of-300 lets one GC/style hitch
  // decide the whole metric (observed 0.07–0.18ms run-to-run spread on
  // the heaviest surface). Block medians match the CPUI leg's
  // median-of-11 discipline.
  const K = 300;
  const reps: number[] = [];
  for (let r = 0; r < 5; r++) {
    const t0 = performance.now();
    for (let i = 0; i < K; i++) invalidate();
    reps.push((performance.now() - t0) / K);
  }
  reps.sort((a, b) => a - b);
  const reflowMean = reps[2] ?? reps[reps.length - 1] ?? 0;

  const deltas: number[] = [];
  const r0 = performance.now();
  await new Promise<void>((resolve) => {
    let last = 0;
    const tick = (t: number) => {
      if (last !== 0) deltas.push(t - last);
      last = t;
      if (t - r0 < 200) requestAnimationFrame(tick);
      else resolve();
    };
    requestAnimationFrame(tick);
  });
  deltas.sort((a, b) => a - b);
  const rafMedian = deltas[Math.floor(deltas.length / 2)] ?? 0;

  return {
    frame_ms: reflowMean,
    method: "forced-reflow-blockmedian-of-5x300",
    raf_median_ms: rafMedian,
  };
}

function inflateFirst(match: { role?: string; label?: string; text?: string }): boolean {
  const el = findMatches(match)[0] as HTMLElement | undefined;
  if (!el) return false;
  el.style.padding = "40px";
  return true;
}

declare global {
  interface Window {
    __storyRunner?: {
      ready: boolean;
      freeze: () => void;
      settle: () => Promise<void>;
      observe: () => Promise<{ text: string; nodes: ObservedNode[] }>;
      find: (match: { role?: string; label?: string; text?: string }) => Promise<ObservedNode[]>;
      act: typeof act;
      drop: (match: { role?: string; label?: string; text?: string }) => boolean;
      dropAsset: () => number;
      inflate: (match: { role?: string; label?: string; text?: string }) => boolean;
      tokens: () => Record<string, string>;
      assets: () => { icon: number; svg: number; img: number };
      perf: () => Promise<{
        frame_ms: number;
        method: string;
        raf_median_ms: number;
      }>;
    };
  }
}

function Runner() {
  const { story, kase, theme } = params();
  const [state, setState] = useState<"loading" | "error" | "ready">("loading");
  const [err, setErr] = useState("");

  useEffect(() => {
    const root = document.documentElement;
    root.classList.toggle("dark", theme !== "light");
    root.classList.toggle("light", theme === "light");
  }, [theme]);

  useEffect(() => {
    const manifest = Object.values(manifests).find((m) => m.id === story);
    const c = manifest?.cases.find((x) => x.id === kase);
    if (!manifest || !c) {
      setErr(`story/case not found: ${story}/${kase}`);
      setState("error");
      return;
    }
    preloadComponents(c.root).then(
      () => setState("ready"),
      (e) => {
        setErr(String(e));
        setState("error");
      },
    );
    // eslint-disable-next-line react-hooks/exhaustive-deps -- story/kase select the manifest entry once
  }, [story, kase]);

  useEffect(() => {
    window.__storyRunner = {
      ready: state === "ready",
      freeze: freezeInfiniteAnimations,
      settle: settleAnimations,
      observe: async () => {
        // Portaled popups (dialog/sheet/menu/tooltip) mount on document.body,
        // outside #story-root — observe the whole page.
        await settleAnimations();
        return collect(document.body);
      },
      find: async (match) => {
        await settleAnimations();
        return findMatches(match).map((el) => {
          const r = el.getBoundingClientRect();
          return {
            role: roleOf(el),
            label: labelOf(el),
            bounds: { x: r.x, y: r.y, w: r.width, h: r.height },
          };
        });
      },
      act,
      drop(match: { role?: string; label?: string; text?: string }) {
        const el = findMatches(match)[0];
        if (el) {
          el.remove();
          return true;
        }
        return false;
      },
      dropAsset() {
        const root = document.getElementById("story-root");
        const el = root?.querySelector("svg.lucide, svg, img");
        if (el) {
          el.remove();
          return 1;
        }
        return 0;
      },
      inflate: inflateFirst,
      tokens: collectTokens,
      assets: collectAssets,
      perf: measureFrameMs,
    };
    return () => {
      delete window.__storyRunner;
    };
  }, [state]);

  if (state === "error") return <pre data-story-runner-error>{err}</pre>;
  const manifest = Object.values(manifests).find((m) => m.id === story);
  const c = manifest?.cases.find((x) => x.id === kase);
  return (
    <div id="story-root" className="min-h-screen bg-background p-6 text-foreground">
      {c?.root ? renderNode(c.root, 0) : null}
    </div>
  );
}

// Vite can re-evaluate this module without a full reload (dep
// re-optimization, HMR). Reuse the existing root so a second evaluation
// re-renders instead of mounting a duplicate tree on #root.
const w = window as unknown as { __storyRoot?: ReturnType<typeof createRoot> };
w.__storyRoot ??= createRoot(document.getElementById("root")!);
w.__storyRoot.render(
  <StrictMode>
    <Runner />
  </StrictMode>,
);
