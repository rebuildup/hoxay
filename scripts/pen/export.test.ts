/*
 * Fail-closed tests for scripts/pen/export.sh (#1312 review): the
 * exporter must reject stale/missing/partial/wrong-dimension outputs,
 * unsafe ids, unopened documents and source mutation — never hash
 * whatever happens to be in the output directory.
 *
 * The interactive CLI is replaced by a stub (PEN_EXPORT_CLI) that
 * emulates `interactive -a desktop`: it answers get_app_state and
 * "exports" synthetic PNGs whose dimensions/skips/mutations are driven
 * by STUB_* env vars. No desktop app, secret or network is touched.
 */
import { afterEach, describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import {
  chmodSync, copyFileSync, existsSync, mkdtempSync, mkdirSync, readdirSync,
  readFileSync, realpathSync, rmSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

const REPO = join(import.meta.dir, "..", "..");
const EXPORT_SH = join(REPO, "scripts", "pen", "export.sh");
const SOURCE = "docs/design/mockups/hoxay-shell.pen";
const MANIFEST = "docs/design/evidence/1303/manifest.json";

const STUB = `#!/usr/bin/env python3
import os, re, struct, sys, zlib

data = sys.stdin.read()
if "get_app_state" in data:
    print('{"message": "# Current App State\\\\n\\\\n## Open Documents\\\\n- \`' + os.environ["STUB_DOC_URI"] + '\`: hoxay-shell.pen"}')
    sys.exit(0)

def chunk(tag, payload):
    return (struct.pack(">I", len(payload)) + tag + payload
            + struct.pack(">I", zlib.crc32(tag + payload) & 0xFFFFFFFF))

def png(w, h):
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    row = b"\\x00" + b"\\x00" * (w * 3)
    raw = row * h
    return (b"\\x89PNG\\r\\n\\x1a\\n" + chunk(b"IHDR", ihdr)
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))

skip = set(filter(None, os.environ.get("STUB_SKIP", "").split(",")))
dims = os.environ.get("STUB_DIMS", "")
mutate = os.environ.get("STUB_MUTATE") == "1"

for m in re.finditer(r'Export\\(\\[\\\\"([^\\\\"]+)\\\\"\\], \\\\"png\\\\", \\\\"([^\\\\"]+)\\\\"', data):
    node_id, outdir = m.group(1), m.group(2)
    print("Exported " + os.path.join(outdir, node_id + ".png"))
    if node_id in skip:
        continue
    if mutate:
        with open(os.path.join(os.path.dirname(__file__), "${SOURCE}"), "ab") as f:
            f.write(b"x")
    w, h = (map(int, dims.split("x")) if dims else (1440, 924))
    with open(os.path.join(outdir, node_id + ".png"), "wb") as f:
        f.write(png(w, h))
`;

const dirs: string[] = [];
afterEach(() => {
  for (const d of dirs.splice(0)) {
    rmSync(d, { recursive: true, force: true, maxRetries: 3 });
    expect(existsSync(d)).toBe(false);
  }
});

function setup(): { dir: string; stub: string } {
  const dir = mkdtempSync(join(realpathSync(tmpdir()), "pen-export-test-"));
  dirs.push(dir);
  // Exercise the exporter's real script-relative lookup in a private tree.
  // Even an interrupted or delayed stub can only append to its own fixture.
  const script = join(dir, "scripts/pen/export.sh");
  mkdirSync(dirname(script), { recursive: true });
  copyFileSync(EXPORT_SH, script);
  mkdirSync(dirname(join(dir, MANIFEST)), { recursive: true });
  copyFileSync(join(REPO, MANIFEST), join(dir, MANIFEST));
  mkdirSync(dirname(join(dir, SOURCE)), { recursive: true });
  writeFileSync(join(dir, SOURCE), "synthetic");
  mkdirSync(join(dir, "scratch"));
  const stub = join(dir, "stub-cli");
  writeFileSync(stub, STUB);
  chmodSync(stub, 0o755);
  return { dir, stub };
}

function run(
  stub: string,
  outDir: string,
  ids: string[],
  env: Record<string, string> = {},
) {
  const dir = dirname(stub);
  const source = join(dir, SOURCE).replaceAll("\\", "/");
  const scratch = join(dir, "scratch");
  const script = join(dir, "scripts/pen/export.sh").replaceAll("\\", "/");
  const result = spawnSync("bash", [script, outDir.replaceAll("\\", "/"), ...ids], {
    encoding: "utf8",
    env: {
      ...process.env,
      PEN_EXPORT_CLI: stub.replaceAll("\\", "/"),
      TMPDIR: scratch.replaceAll("\\", "/"),
      PEN_EXPORT_OPEN_DOC: "0",
      STUB_DOC_URI: process.platform === "win32" ? `file:///${source}` : `file://${source}`,
      STUB_MUTATE: "0",
      STUB_SKIP: "",
      STUB_DIMS: "",
      ...env,
    },
  });
  expect(result.error).toBeUndefined();
  expect(result.signal).toBeNull();
  expect(readdirSync(scratch)).toEqual([]);
  return result;
}

describe("scripts/pen/export.sh", () => {
  test("exports requested manifest frames at scale-1 dims and prints digests", () => {
    const { dir, stub } = setup();
    const out = join(dir, "out");
    const r = run(stub, out, ["rQn7x", "oEOh5"]);
    expect(r.status).toBe(0);
    expect(readFileSync(join(dir, SOURCE), "utf8")).toBe("synthetic");
    expect(r.stdout).toContain("export: PASS 2 frame(s)");
    for (const id of ["rQn7x", "oEOh5"]) {
      expect(existsSync(join(out, `${id}.png`))).toBe(true);
      expect(r.stdout).toContain(`${id}.png`);
    }
  });

  test("rejects a missing export (partial interactive output)", () => {
    const { dir, stub } = setup();
    const r = run(stub, join(dir, "out"), ["rQn7x", "oEOh5"], {
      STUB_SKIP: "oEOh5",
    });
    expect(r.status).not.toBe(0);
    expect(r.stderr + r.stdout).toMatch(/expected 2 exports, interactive reported 1|missing/);
  });

  test("rejects stale pre-existing output instead of hashing it", () => {
    const { dir, stub } = setup();
    const out = join(dir, "out");
    mkdirSync(out, { recursive: true });
    writeFileSync(join(out, "rQn7x.png"), "stale");
    const r = run(stub, out, ["rQn7x"]);
    expect(r.status).not.toBe(0);
    expect(r.stderr).toContain("stale output exists");
  });

  test("rejects wrong pixel dimensions vs the manifest", () => {
    const { dir, stub } = setup();
    const r = run(stub, join(dir, "out"), ["rQn7x"], { STUB_DIMS: "100x100" });
    expect(r.status).not.toBe(0);
    expect(r.stderr).toContain("dims 100x100 != manifest 1440x924");
  });

  test("rejects unsafe node ids before building execute input", () => {
    const { dir, stub } = setup();
    const r = run(stub, join(dir, "out"), ['bad"id']);
    expect(r.status).not.toBe(0);
    expect(r.stderr).toContain("unsafe node id");
  });

  test("rejects when the document is not open in the desktop app", () => {
    const { dir } = setup();
    const closed = join(dir, "closed-stub");
    writeFileSync(
      closed,
      STUB.replace('os.environ["STUB_DOC_URI"]', '"file:///nonexistent.pen"'),
    );
    chmodSync(closed, 0o755);
    const r = run(closed, join(dir, "out"), ["rQn7x"]);
    expect(r.status).not.toBe(0);
    expect(r.stderr).toContain("not open in pen.dev app");
  });

  test("detects source mutation during export", () => {
    const { dir, stub } = setup();
    const r = run(stub, join(dir, "out"), ["rQn7x"], { STUB_MUTATE: "1" });
    expect(readFileSync(join(dir, SOURCE), "utf8")).toBe("syntheticx");
    expect(r.status).toBe(1);
    expect(r.stderr).toContain("source .pen mutated");
  });
});
