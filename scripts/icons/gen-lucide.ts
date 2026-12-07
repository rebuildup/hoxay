#!/usr/bin/env bun
/**
 * Generates `../../crates/ui-cpui/src/part02/lucide.rs` — canonical lucide glyph
 * tables for the CPUI shell (#1015).
 *
 * The Electron canonical renders `lucide-react` SVG icons (stroke 2 on
 * a 24×24 grid, round caps/joins). cpui-icons (`IconName`) is a
 * different stroke approximation set — a glyph substitution, not an
 * AA difference. This script reads the installed lucide-react icon
 * nodes, flattens every element to line segments in 24-grid units,
 * and emits a Rust table consumed by `Painter::icon_strokes`.
 *
 * Usage: bun scripts/icons/gen-lucide.ts <icon-name> [<icon-name>...]
 *   icon-name: lucide file stem, e.g. `search`, `chevron-down`,
 *   `square-terminal`. Output is deterministic; regenerate after a
 *   lucide-react version bump and record the version in the header.
 */
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dir, "../..");
const LUCIDE = resolve(ROOT, "node_modules/lucide-react/dist/esm/icons");
const OUT = resolve(ROOT, "crates/ui-cpui/src/part02/lucide.rs");

// ---------- SVG path parsing ----------

type Pt = [number, number];
type Seg = [Pt, Pt]; // flattened line segment

const CMD_RE = /([MmLlHhVvCcSsQqTtAaZz])|(-?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?)/g;

/** Tokenize a path `d` into (command, args[]) pairs. */
function tokenize(d: string): [string, number[]][] {
  const tokens: (string | number)[] = [];
  for (const m of d.matchAll(CMD_RE)) {
    if (m[1] !== undefined) tokens.push(m[1]);
    else tokens.push(Number(m[2]));
  }
  const out: [string, number[]][] = [];
  let i = 0;
  while (i < tokens.length) {
    const cmd = tokens[i++] as string;
    const args: number[] = [];
    // arity per command; Z takes none
    const arity: Record<string, number> = {
      M: 2, L: 2, H: 1, V: 1, C: 6, S: 4, Q: 4, T: 2, A: 7, Z: 0,
    };
    const n = arity[cmd.toUpperCase()];
    if (n === 0) {
      out.push([cmd, args]);
      continue;
    }
    while (i < tokens.length && typeof tokens[i] === "number") {
      const take = tokens.slice(i, i + n);
      if (take.length < n) break;
      args.push(...(take as number[]));
      i += n;
      // M/m consume every following coordinate pair as one group —
      // pairs after the first are implicit linetos, handled by the
      // flattener. Other commands repeat their full arity.
    }
    out.push([cmd, args]);
  }
  return out;
}

function cubicAt(p0: Pt, p1: Pt, p2: Pt, p3: Pt, t: number): Pt {
  const mt = 1 - t;
  const a = mt * mt * mt, b = 3 * mt * mt * t, c = 3 * mt * t * t, d = t * t * t;
  return [
    a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0],
    a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1],
  ];
}

/** Flatten a cubic bezier to `n` segments. */
function flattenCubic(p0: Pt, p1: Pt, p2: Pt, p3: Pt, n: number, out: Seg[]) {
  let prev = p0;
  for (let i = 1; i <= n; i++) {
    const p = cubicAt(p0, p1, p2, p3, i / n);
    out.push([prev, p]);
    prev = p;
  }
}

/** Endpoint→center arc conversion (SVG spec F.6.5), sampled directly. */
function arcSegments(
  x1: number, y1: number, rxIn: number, ryIn: number,
  phiDeg: number, largeArc: number, sweep: number,
  x2: number, y2: number, out: Seg[],
) {
  if (rxIn === 0 || ryIn === 0 || (x1 === x2 && y1 === y2)) {
    out.push([[x1, y1], [x2, y2]]);
    return;
  }
  const phi = (phiDeg * Math.PI) / 180;
  const cosP = Math.cos(phi), sinP = Math.sin(phi);
  const dx = (x1 - x2) / 2, dy = (y1 - y2) / 2;
  const x1p = cosP * dx + sinP * dy;
  const y1p = -sinP * dx + cosP * dy;
  let rx = Math.abs(rxIn), ry = Math.abs(ryIn);
  const lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
  if (lambda > 1) {
    const s = Math.sqrt(lambda);
    rx *= s; ry *= s;
  }
  const num = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p;
  const den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
  let co = den === 0 ? 0 : Math.sqrt(Math.max(0, num / den));
  if (largeArc === sweep) co = -co;
  const cxp = (co * rx * y1p) / ry;
  const cyp = (-co * ry * x1p) / rx;
  const cx = cosP * cxp - sinP * cyp + (x1 + x2) / 2;
  const cy = sinP * cxp + cosP * cyp + (y1 + y2) / 2;
  const angle = (ux: number, uy: number, vx: number, vy: number) => {
    const d = Math.hypot(ux, uy) * Math.hypot(vx, vy);
    let c = (ux * vx + uy * vy) / d;
    c = Math.min(1, Math.max(-1, c));
    let a = Math.acos(c);
    if (ux * vy - uy * vx < 0) a = -a;
    return a;
  };
  const theta1 = angle(1, 0, (x1p - cxp) / rx, (y1p - cyp) / ry);
  let dtheta = angle(
    (x1p - cxp) / rx, (y1p - cyp) / ry,
    (-x1p - cxp) / rx, (-y1p - cyp) / ry,
  );
  if (!sweep && dtheta > 0) dtheta -= 2 * Math.PI;
  if (sweep && dtheta < 0) dtheta += 2 * Math.PI;
  // ~1 segment per 10° keeps flattening error far below a device pixel.
  const n = Math.max(2, Math.ceil(Math.abs(dtheta) / (Math.PI / 18)));
  let prev: Pt = [x1, y1];
  for (let i = 1; i <= n; i++) {
    const t = theta1 + (dtheta * i) / n;
    const p: Pt = [
      cx + rx * Math.cos(t) * cosP - ry * Math.sin(t) * sinP,
      cy + rx * Math.cos(t) * sinP + ry * Math.sin(t) * cosP,
    ];
    out.push([prev, p]);
    prev = p;
  }
}

/** Flatten an SVG path `d` to line segments (grid units). */
export function flattenPath(d: string): Seg[] {
  const segs: Seg[] = [];
  const toks = tokenize(d);
  let cx = 0, cy = 0;          // current point
  let sx = 0, sy = 0;          // subpath start
  let px = 0, py = 0;          // previous cubic control (for S)
  let qx = 0, qy = 0;          // previous quad control (for T)
  let prevCmd = "";
  const line = (x: number, y: number) => {
    segs.push([[cx, cy], [x, y]]);
    cx = x; cy = y;
  };
  const CUBIC_N = 16;

  for (const [cmdRaw, args] of toks) {
    const rel = cmdRaw >= "a" && cmdRaw <= "z";
    const cmd = cmdRaw.toUpperCase();
    const ax = (v: number) => (rel ? cx + v : v);
    const ay = (v: number) => (rel ? cy + v : v);
    const n = args.length;

    if (cmd === "M") {
      // first pair moves, rest are implicit lines
      for (let i = 0; i + 1 < n; i += 2) {
        const x = ax(args[i]), y = ay(args[i + 1]);
        if (i === 0) { cx = x; cy = y; sx = x; sy = y; }
        else line(x, y);
      }
    } else if (cmd === "L") {
      for (let i = 0; i + 1 < n; i += 2) line(ax(args[i]), ay(args[i + 1]));
    } else if (cmd === "H") {
      for (let i = 0; i < n; i++) line(rel ? cx + args[i] : args[i], cy);
    } else if (cmd === "V") {
      for (let i = 0; i < n; i++) line(cx, rel ? cy + args[i] : args[i]);
    } else if (cmd === "C") {
      for (let i = 0; i + 5 < n; i += 6) {
        const p1: Pt = [ax(args[i]), ay(args[i + 1])];
        const p2: Pt = [ax(args[i + 2]), ay(args[i + 3])];
        const p3: Pt = [ax(args[i + 4]), ay(args[i + 5])];
        flattenCubic([cx, cy], p1, p2, p3, CUBIC_N, segs);
        px = p2[0]; py = p2[1];
        cx = p3[0]; cy = p3[1];
      }
    } else if (cmd === "S") {
      for (let i = 0; i + 3 < n; i += 4) {
        // reflect previous cubic control point
        const p1: Pt = prevCmd === "C" || prevCmd === "S"
          ? [2 * cx - px, 2 * cy - py] : [cx, cy];
        const p2: Pt = [ax(args[i]), ay(args[i + 1])];
        const p3: Pt = [ax(args[i + 2]), ay(args[i + 3])];
        flattenCubic([cx, cy], p1, p2, p3, CUBIC_N, segs);
        px = p2[0]; py = p2[1];
        cx = p3[0]; cy = p3[1];
      }
    } else if (cmd === "Q") {
      for (let i = 0; i + 3 < n; i += 4) {
        const q: Pt = [ax(args[i]), ay(args[i + 1])];
        const p1: Pt = [cx + (2 / 3) * (q[0] - cx), cy + (2 / 3) * (q[1] - cy)];
        const p2: Pt = [ax(args[i + 2]) + (2 / 3) * (q[0] - ax(args[i + 2])),
                        ay(args[i + 3]) + (2 / 3) * (q[1] - ay(args[i + 3]))];
        const p3: Pt = [ax(args[i + 2]), ay(args[i + 3])];
        flattenCubic([cx, cy], p1, p2, p3, CUBIC_N, segs);
        qx = q[0]; qy = q[1];
        cx = p3[0]; cy = p3[1];
      }
    } else if (cmd === "T") {
      for (let i = 0; i + 1 < n; i += 2) {
        const q: Pt = prevCmd === "Q" || prevCmd === "T"
          ? [2 * cx - qx, 2 * cy - qy] : [cx, cy];
        const p3: Pt = [ax(args[i]), ay(args[i + 1])];
        const p1: Pt = [cx + (2 / 3) * (q[0] - cx), cy + (2 / 3) * (q[1] - cy)];
        const p2: Pt = [p3[0] + (2 / 3) * (q[0] - p3[0]), p3[1] + (2 / 3) * (q[1] - p3[1])];
        flattenCubic([cx, cy], p1, p2, p3, CUBIC_N, segs);
        qx = q[0]; qy = q[1];
        cx = p3[0]; cy = p3[1];
      }
    } else if (cmd === "A") {
      for (let i = 0; i + 6 < n; i += 7) {
        const x2 = ax(args[i + 5]), y2 = ay(args[i + 6]);
        arcSegments(cx, cy, args[i], args[i + 1], args[i + 2],
          args[i + 3], args[i + 4], x2, y2, segs);
        cx = x2; cy = y2;
      }
    } else if (cmd === "Z") {
      if (cx !== sx || cy !== sy) segs.push([[cx, cy], [sx, sy]]);
      cx = sx; cy = sy;
    }
    prevCmd = cmd;
  }
  return segs;
}

// ---------- lucide element conversion ----------

type IconNode = [string, Record<string, string>];

function num(v: string | undefined, fallback = 0): number {
  const n = Number(v);
  return Number.isFinite(n) ? n : fallback;
}

/** Convert one lucide icon node element to flattened segments. */
function elementSegments(tag: string, a: Record<string, string>, out: Seg[]) {
  switch (tag) {
    case "path":
      out.push(...flattenPath(a.d ?? ""));
      break;
    case "circle": {
      const cx = num(a.cx), cy = num(a.cy), r = num(a.r);
      const n = 48;
      let prev: Pt = [cx + r, cy];
      for (let i = 1; i <= n; i++) {
        const t = (i / n) * Math.PI * 2;
        const p: Pt = [cx + r * Math.cos(t), cy + r * Math.sin(t)];
        out.push([prev, p]);
        prev = p;
      }
      break;
    }
    case "ellipse": {
      const cx = num(a.cx), cy = num(a.cy), rx = num(a.rx), ry = num(a.ry);
      const n = 48;
      let prev: Pt = [cx + rx, cy];
      for (let i = 1; i <= n; i++) {
        const t = (i / n) * Math.PI * 2;
        const p: Pt = [cx + rx * Math.cos(t), cy + ry * Math.sin(t)];
        out.push([prev, p]);
        prev = p;
      }
      break;
    }
    case "rect": {
      const x = num(a.x), y = num(a.y), w = num(a.width), h = num(a.height);
      const rx = num(a.rx ?? a.ry), ry = num(a.ry ?? a.rx);
      if (!rx && !ry) {
        out.push(
          [[x, y], [x + w, y]], [[x + w, y], [x + w, y + h]],
          [[x + w, y + h], [x, y + h]], [[x, y + h], [x, y]],
        );
      } else {
        // rounded rect: lines + corner arcs sampled
        const r = Math.min(rx || ry, ry || rx, w / 2, h / 2);
        const arc = (cx: number, cy: number, a0: number, a1: number) => {
          const n = 8;
          let prev: Pt = [cx + r * Math.cos(a0), cy + r * Math.sin(a0)];
          for (let i = 1; i <= n; i++) {
            const t = a0 + ((a1 - a0) * i) / n;
            const p: Pt = [cx + r * Math.cos(t), cy + r * Math.sin(t)];
            out.push([prev, p]);
            prev = p;
          }
        };
        out.push([[x + r, y], [x + w - r, y]]);
        arc(x + w - r, y + r, -Math.PI / 2, 0);
        out.push([[x + w, y + r], [x + w, y + h - r]]);
        arc(x + w - r, y + h - r, 0, Math.PI / 2);
        out.push([[x + w - r, y + h], [x + r, y + h]]);
        arc(x + r, y + h - r, Math.PI / 2, Math.PI);
        out.push([[x, y + h - r], [x, y + r]]);
        arc(x + r, y + r, Math.PI, Math.PI * 1.5);
      }
      break;
    }
    case "line":
      out.push([[num(a.x1), num(a.y1)], [num(a.x2), num(a.y2)]]);
      break;
    case "polyline":
    case "polygon": {
      const pts = (a.points ?? "").trim().split(/[\s,]+/).map(Number);
      for (let i = 0; i + 3 < pts.length; i += 2) {
        out.push([[pts[i], pts[i + 1]], [pts[i + 2], pts[i + 3]]]);
      }
      if (tag === "polygon" && pts.length >= 4) {
        out.push([[pts[pts.length - 2], pts[pts.length - 1]], [pts[0], pts[1]]]);
      }
      break;
    }
    default:
      throw new Error(`unsupported lucide element <${tag}>`);
  }
}

// ---------- Rust emission ----------

const rustIdent = (name: string) =>
  name.split("-").map((p) => p[0].toUpperCase() + p.slice(1)).join("");

function fmtQuads(segs: Seg[]): string {
  const vals: string[] = [];
  for (const [[x0, y0], [x1, y1]] of segs) {
    for (const v of [x0, y0, x1, y1]) {
      // round to 1/1000 grid unit — far below render precision
      const r = Math.round(v * 1000) / 1000;
      vals.push(Number.isInteger(r) ? `${r}.0` : `${r}`);
    }
  }
  const lines: string[] = [];
  for (let i = 0; i < vals.length; i += 8) {
    lines.push(`    ${vals.slice(i, i + 8).map((v) => `${v}`).join(", ")},`);
  }
  return lines.join("\n");
}

async function main() {
  const names = process.argv.slice(2);
  if (names.length === 0) {
    console.error("usage: bun scripts/icons/gen-lucide.ts <icon-name>...");
    process.exit(1);
  }
  const pkg = JSON.parse(
    await Bun.file(resolve(ROOT, "node_modules/lucide-react/package.json")).text(),
  );
  const tables: string[] = [];
  const variants: string[] = [];
  for (const name of names) {
    const mod = await import(resolve(LUCIDE, `${name}.js`));
    const node = mod.__iconNode as IconNode[];
    if (!node) throw new Error(`no __iconNode for ${name}`);
    const segs: Seg[] = [];
    for (const [tag, attrs] of node) elementSegments(tag, attrs, segs);
    if (segs.length === 0) throw new Error(`${name}: no segments`);
    const ident = rustIdent(name);
    variants.push(`    ${ident},`);
    tables.push(
      `static ${ident.toUpperCase()}_SEGMENTS: [f32; ${segs.length * 4}] = [\n${fmtQuads(segs)}\n];`,
    );
  }
  const body = `//! Canonical lucide glyphs for the CPUI shell (#1015) — GENERATED.
//!
//! Source: lucide-react ${pkg.version} icon nodes, flattened to stroke
//! segments on the 24x24 grid (round caps; joins approximate lucide's
//! round linejoin). Rendered through \`Painter::icon_strokes\`.
//! Regenerate: \`bun scripts/icons/gen-lucide.ts <names...>\`.

/// A canonical lucide icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
${variants.join("\n")}
}

/// Lucide stroke width in grid units (lucide-react default).
const STROKE_WIDTH: f32 = 2.0;

${tables.join("\n\n")}

impl Icon {
    /// \`(segments, stroke_width)\`: segments are \`[x0, y0, x1, y1, …]\`
    /// pairs in 24-grid units.
    pub fn strokes(self) -> (&'static [f32], f32) {
        match self {
${names.map((n) => `            Icon::${rustIdent(n)} => (${rustIdent(n).toUpperCase()}_SEGMENTS.as_slice(), STROKE_WIDTH),`).join("\n")}
        }
    }
}
`;
  writeFileSync(OUT, body);
  console.log(`wrote ${OUT} (${names.length} icons)`);
}

await main();
