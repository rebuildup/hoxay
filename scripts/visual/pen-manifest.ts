#!/usr/bin/env bun
/*
 * Pen reference manifest builder/verifier (#1318, ADR-0043/#1309).
 *
 * Binds the accepted Pen source identity to the committed review
 * exports so a visual-evidence bundle can prove which design revision
 * it was judged against:
 *
 *   pen.commit / pen.blob — git commit + blob SHA of
 *     docs/design/mockups/hoxay-shell.pen at HEAD (blob SHA is the
 *     content identity; it changes on ANY Pen edit, mapped or not)
 *   pen.sha256           — raw byte digest of the same file
 *   exports[]            — the 1303 manifest frames with per-file
 *     sha256 + byte size (the committed lossless WebP set is the
 *     reusable design reference; live Desktop/secret access is NOT
 *     required to consume it)
 *
 * Commands:
 *   bun scripts/visual/pen-manifest.ts build [out.json]
 *       Derive and write the manifest (default:
 *       docs/design/evidence/1303/reference.json).
 *   bun scripts/visual/pen-manifest.ts verify <manifest.json>
 *       Re-derive and deep-compare; exit 1 on any drift (Pen edit,
 *       export tampering, missing file). This is the fail-closed check
 *       tickets/CI run before trusting a reference bundle.
 */
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

const REPO = join(import.meta.dir, "..", "..");
const PEN_PATH = "docs/design/mockups/hoxay-shell.pen";
const MANIFEST_1303 = "docs/design/evidence/1303/manifest.json";
const DEFAULT_OUT = "docs/design/evidence/1303/reference.json";

const git = (...args: string[]) =>
  execFileSync("git", args, { cwd: REPO, encoding: "utf8" }).trim();
const sha256 = (b: Buffer | string) => createHash("sha256").update(b).digest("hex");

type Frame1303 = { page: string; id: string; name: string; width: number; height: number; file: string };
type Viewport = { width: number; height: number };
type PenNode = {
  id: string;
  name: string;
  type: string;
  width?: unknown;
  height?: unknown;
  theme?: { mode?: unknown };
  ref?: string;
  children?: PenNode[];
};

export interface PenReference {
  schemaVersion: 1;
  kind: "pen-reference";
  pen: {
    path: string;
    commit: string;
    blob: string;
    sha256: string;
  };
  sourceManifest: string;
  exports: {
    page: string;
    id: string;
    name: string;
    width: number;
    height: number;
    theme: "dark" | "light";
    /** App window within the export, or null for a standalone surface reference. */
    windowViewport: Viewport | null;
    file: string;
    sha256: string;
    bytes: number;
  }[];
  generatedAt: string;
  generator: string;
}

function indexPenNodes(children: PenNode[], index = new Map<string, PenNode>()): Map<string, PenNode> {
  for (const node of children) {
    if (index.has(node.id)) throw new Error(`duplicate Pen node ${node.id}`);
    index.set(node.id, node);
    if (node.children) indexPenNodes(node.children, index);
  }
  return index;
}

/**
 * Nodes structurally available to an export, including reusable Pen components.
 * The comparison still determines which instance or variant is visible.
 */
export function penExportNodes(reference: PenReference, exportId: string): ReadonlySet<string> {
  const bytes = readFileSync(join(REPO, PEN_PATH));
  if (sha256(bytes) !== reference.pen.sha256) {
    throw new Error("Pen source does not match the reference digest");
  }
  const index = indexPenNodes((JSON.parse(bytes.toString("utf8")) as { children: PenNode[] }).children);
  const seen = new Set<string>();
  const visit = (id: string) => {
    if (seen.has(id)) return;
    const node = index.get(id);
    if (!node) throw new Error(`export ${exportId}: missing Pen node ${id}`);
    seen.add(id);
    for (const child of node.children ?? []) visit(child.id);
    if (node.ref) visit(node.ref);
  };
  visit(exportId);
  return seen;
}

function resolveWindowViewport(frame: Frame1303, node: PenNode): Viewport | null {
  const windows = (node.children ?? []).filter((child) => child.name === "Window" && child.type === "frame");
  if (!windows.length && frame.page !== "Pages") return null;
  const [window] = windows;
  if (windows.length !== 1 || typeof window.width !== "number" || typeof window.height !== "number" ||
      !Number.isInteger(window.width) || !Number.isInteger(window.height) ||
      window.width < 1 || window.height < 1 || window.width > frame.width || window.height > frame.height) {
    throw new Error(`export ${frame.id}: expected one bounded Pen Window frame`);
  }
  return { width: window.width, height: window.height };
}

export function buildReference(): PenReference {
  const penAbs = join(REPO, PEN_PATH);
  if (!existsSync(penAbs)) throw new Error(`missing ${PEN_PATH}`);
  const penBytes = readFileSync(penAbs);
  const penNodes = indexPenNodes((JSON.parse(penBytes.toString("utf8")) as { children: PenNode[] }).children);
  const m1303 = JSON.parse(readFileSync(join(REPO, MANIFEST_1303), "utf8")) as {
    exports: Frame1303[];
  };
  const exports = m1303.exports.map((e) => {
    const node = penNodes.get(e.id);
    if (!node) throw new Error(`export ${e.id}: missing Pen node`);
    const theme = node.theme?.mode;
    if (theme !== "dark" && theme !== "light") {
      throw new Error(`export ${e.id}: expected an explicit Pen theme`);
    }
    const fileAbs = join(REPO, "docs/design/evidence/1303", e.file);
    if (!existsSync(fileAbs)) throw new Error(`missing export ${e.file}`);
    const bytes = readFileSync(fileAbs);
    return { ...e, sha256: sha256(bytes), bytes: bytes.length, windowViewport: resolveWindowViewport(e, node), theme };
  });
  return {
    schemaVersion: 1,
    kind: "pen-reference",
    pen: {
      path: PEN_PATH,
      commit: git("rev-parse", "HEAD"),
      blob: git("rev-parse", `HEAD:${PEN_PATH}`),
      sha256: sha256(penBytes),
    },
    sourceManifest: MANIFEST_1303,
    exports,
    generatedAt: new Date().toISOString(),
    generator: "scripts/visual/pen-manifest.ts",
  };
}

/** Field-level diff between a stored manifest and a fresh derivation. */
export function diffReference(stored: PenReference, fresh: PenReference): string[] {
  const diffs: string[] = [];
  // `commit` is provenance only — HEAD advances every commit; content
  // identity is blob + byte sha256.
  for (const k of ["blob", "sha256"] as const) {
    if (stored.pen[k] !== fresh.pen[k]) {
      diffs.push(`pen.${k}: stored ${stored.pen[k]} != current ${fresh.pen[k]}`);
    }
  }
  const byId = new Map(fresh.exports.map((e) => [e.id, e]));
  for (const e of stored.exports) {
    const f = byId.get(e.id);
    if (!f) { diffs.push(`export ${e.id}: missing from current manifest`); continue; }
    for (const k of ["sha256", "bytes", "width", "height", "file", "theme"] as const) {
      if (e[k] !== f[k]) diffs.push(`export ${e.id}.${k}: stored ${e[k]} != current ${f[k]}`);
    }
    const storedViewport = e.windowViewport;
    const freshViewport = f.windowViewport;
    if (freshViewport === null
      ? storedViewport !== null
      : storedViewport?.width !== freshViewport.width || storedViewport?.height !== freshViewport.height) {
      diffs.push(`export ${e.id}.windowViewport: stored ${JSON.stringify(storedViewport)} != current ${JSON.stringify(freshViewport)}`);
    }
  }
  for (const f of fresh.exports) {
    if (!stored.exports.some((e) => e.id === f.id)) diffs.push(`export ${f.id}: not in stored manifest`);
  }
  return diffs;
}

export function loadVerifiedReference(path = join(REPO, DEFAULT_OUT)): PenReference {
  const stored = JSON.parse(readFileSync(path, "utf8")) as PenReference;
  const diffs = diffReference(stored, buildReference());
  if (diffs.length) throw new Error(diffs.join("\n"));
  return stored;
}

if (import.meta.main) {
  const [cmd, arg] = process.argv.slice(2);
  if (cmd === "build") {
    const out = resolve(REPO, arg ?? DEFAULT_OUT);
    const ref = buildReference();
    writeFileSync(out, JSON.stringify(ref, null, 2) + "\n");
    console.log(`pen-manifest: wrote ${out} (${ref.exports.length} exports, blob ${ref.pen.blob.slice(0, 12)})`);
  } else if (cmd === "verify") {
    if (!arg) { console.error("usage: pen-manifest.ts verify <manifest.json>"); process.exit(2); }
    try {
      const stored = loadVerifiedReference(arg);
      console.log(`pen-manifest: PASS (${stored.exports.length} exports, blob ${stored.pen.blob.slice(0, 12)})`);
    } catch (error) {
      console.error(`pen-manifest: FAIL — ${error}`);
      process.exit(1);
    }
  } else {
    console.error("usage: pen-manifest.ts <build [out.json]|verify <manifest.json>>");
    process.exit(2);
  }
}
