#!/usr/bin/env bun
/**
 * Icon parity ledger check (issue #874, program #801).
 *
 * Validates docs/migration/ledger/icon.json (schema_version 1) — the
 * ledger recording, per Electron `lucide-react` import under `src/`,
 * the GPUI `UiIcon` variant and bundled SVG that replaces it — then
 * guards the two ways parity can silently regress:
 *
 *  - a new lucide-react import lands in `src/` without a ledger entry
 *    (or a ledger entry goes stale after the Electron import is gone);
 *  - a mapped entry stops resolving: the `UiIcon` variant disappears
 *    from `crates/herdr-ui/src/icons/registry.rs`, the `asset_path` arm is
 *    dropped, or the bundled SVG under `crates/herdr-ui/assets` is
 *    removed or ceases to be a `currentColor` Lucide SVG;
 *  - a GPUI surface reintroduces a text-glyph stand-in (`"×"`, `"✎"`,
 *    `"▾"`, …) where Electron renders a Lucide icon. Glyphs Electron
 *    itself renders as text (the terminal find bar's `↑/↓/×`, keyboard
 *    hints, diff `→`, count suffixes) are allowlisted by context.
 *
 * `electron` entries are diffed against a fresh scan of `src/`;
 * `electron_component` entries cover non-lucide icon wrappers
 * (AgentIdentityIcon, RefreshIcon, Spinner, HeaderIconButton, …) and
 * are validated structurally instead.
 *
 * Modes:
 *  - default: run all checks, exit 1 on any violation.
 *  - --self-test: run the same validators against doctored fixtures,
 *    including the negative cases above.
 *
 * Usage: bun scripts/ledger/check-icon.ts [--self-test]
 */
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, posix, resolve, win32 } from "node:path";

const REPO_ROOT = join(import.meta.dir, "../..");
const LEDGER_PATH = join(REPO_ROOT, "docs/migration/ledger/icon.json");
const SRC_DIR = join(REPO_ROOT, "web", "src");
const ICONS_RS = join(REPO_ROOT, "crates/herdr-ui/src/icons/registry.rs");
const GPUI_SRC_DIR = join(REPO_ROOT, "crates/herdr-ui/src");

const SHA_RE = /^[0-9a-f]{40}$/;
const STATUSES = ["mapped", "type-only", "composition"] as const;
type Status = (typeof STATUSES)[number];

interface IconEntry {
  electron?: string;
  electron_component?: string;
  lucide?: string | null;
  gpui?: string | null;
  ui_icon?: string | null;
  asset?: string | null;
  status?: string;
  import_sites?: number;
  files?: string[];
  note?: string;
}
interface Ledger {
  schema_version: number;
  issue: number;
  program: number;
  recorded_at: string;
  source_sha: string;
  icons: IconEntry[];
}

interface ElectronUsage {
  sites: number;
  files: Set<string>;
}

/** Filesystem seam so --self-test can inject fixtures. */
interface Fs {
  readFile(path: string): string;
  exists(path: string): boolean;
  isDirectory(path: string): boolean;
  listFiles(dir: string): string[];
}

// Keep native paths for I/O. Only ledger and fixture keys use '/'.
function repoKey(file: string, root = REPO_ROOT, paths = process.platform === "win32" ? win32 : posix): string {
  const rel = paths.relative(root, file);
  if (!paths.isAbsolute(file) || paths.isAbsolute(rel) || rel === ".." || rel.startsWith(`..${paths.sep}`)) {
    throw new Error(`outside repository: ${file}`);
  }
  return rel.split(paths.sep).join("/") || ".";
}

function listedFileExists(fs: Fs, key: string): boolean {
  if (!key || win32.isAbsolute(key) || key.includes("\\") || key.split("/").some(part => part === ".." || part === ".")) {
    return false;
  }
  const file = join(REPO_ROOT, key);
  return repoKey(file) === key && fs.exists(file);
}

const nodeFs: Fs = {
  readFile: (p) => readFileSync(p, "utf8"),
  exists: (p) => existsSync(p),
  isDirectory: (p) => statSync(p).isDirectory(),
  listFiles: (dir) => readdirSync(dir),
};

function walkFiles(fs: Fs, dir: string, match: RegExp, out: string[] = []): string[] {
  if (!fs.exists(dir)) return out;
  for (const name of fs.listFiles(dir)) {
    const path = join(dir, name);
    if (fs.isDirectory(path)) walkFiles(fs, path, match, out);
    else if (match.test(name)) out.push(path);
  }
  return out;
}

/** Every `lucide-react` import/export specifier under `src/`. */
function scanElectronIcons(fs: Fs, srcDir: string): Map<string, ElectronUsage> {
  const usage = new Map<string, ElectronUsage>();
  const importRe =
    /(?:import|export)\s+(?:type\s+)?\{([^}]*)\}\s*from\s*["']lucide-react["']/gs;
  for (const file of walkFiles(fs, srcDir, /\.tsx?$/)) {
    const text = fs.readFile(file);
    const rel = repoKey(file);
    for (const block of text.matchAll(importRe)) {
      for (const raw of block[1].split(",")) {
        const part = raw.trim();
        if (!part) continue;
        const aliased = part.match(/^(\w+)\s+as\s+\w+$/);
        const name = (aliased?.[1] ?? part.replace(/^type\s+/, "")).trim();
        if (!name) continue;
        const entry = usage.get(name) ?? { sites: 0, files: new Set<string>() };
        entry.sites += 1;
        entry.files.add(rel);
        usage.set(name, entry);
      }
    }
  }
  return usage;
}

/**
 * Map each kebab icon name to its bundled SVG path on disk. The logical
 * asset key stays `icons/<name>.svg` (the `asset_path()` arm consumed by
 * `AgentIconAssets`); the physical file lives wherever `include_bytes!`
 * points, resolved relative to icons.rs.
 */
function iconDiskPaths(iconsRs: string, iconsRsPath: string): Map<string, string> {
  const map = new Map<string, string>();
  const re = /"([a-z0-9-]+)"\s*=>\s*\{?\s*include_bytes!\("([^"]+)"\)/g;
  for (const m of iconsRs.matchAll(re)) {
    map.set(m[1], resolve(iconsRsPath, "..", m[2]));
  }
  return map;
}

/** Verify a `UiIcon::<Variant>` + `icons/<name>.svg` mapping resolves. */
function checkMapping(
  label: string,
  entry: IconEntry,
  enumBlock: string,
  iconsRs: string,
  diskPaths: Map<string, string>,
  fs: Fs,
  errors: string[],
) {
  const uiIcon = entry.ui_icon ?? "";
  const variant = uiIcon.startsWith("UiIcon::") ? uiIcon.slice("UiIcon::".length) : "";
  if (!/^[A-Za-z]\w*$/.test(variant)) {
    errors.push(`${label}: mapped entries need ui_icon "UiIcon::<Variant>"`);
  } else if (!new RegExp(`\\n    ${variant},`).test(enumBlock)) {
    errors.push(`${label}: UiIcon::${variant} missing from icons.rs enum`);
  }
  const asset = entry.asset ?? "";
  if (!/^icons\/[a-z0-9-]+\.svg$/.test(asset)) {
    errors.push(`${label}: asset must look like icons/<name>.svg`);
    return;
  }
  if (!iconsRs.includes(`"${asset}"`))
    errors.push(`${label}: icons.rs asset_path arm for "${asset}" missing`);
  const kebab = asset.slice("icons/".length, -".svg".length);
  const disk = diskPaths.get(kebab);
  if (!disk) {
    errors.push(`${label}: icons.rs include_bytes! arm for "${kebab}" missing`);
  } else if (!listedFileExists(fs, repoKey(disk))) {
    errors.push(`${label}: bundled asset missing at ${repoKey(disk)}`);
  } else {
    const svg = fs.readFile(disk);
    if (!svg.includes("<svg") || !svg.includes("currentColor"))
      errors.push(`${label}: ${asset} is not a currentColor Lucide SVG`);
  }
}

function validateLedger(
  ledger: Ledger,
  electron: Map<string, ElectronUsage>,
  fs: Fs,
): string[] {
  const errors: string[] = [];
  if (ledger.schema_version !== 1) errors.push("schema_version must be 1");
  if (ledger.issue !== 874) errors.push("issue must be 874");
  if (ledger.program !== 801) errors.push("program must be 801");
  if (!SHA_RE.test(ledger.source_sha ?? ""))
    errors.push("source_sha must be a 40-char commit SHA");
  if (!/^\d{4}-\d{2}-\d{2}$/.test(ledger.recorded_at ?? ""))
    errors.push("recorded_at must be YYYY-MM-DD");
  if (!Array.isArray(ledger.icons) || ledger.icons.length === 0) {
    errors.push("icons must be a non-empty array");
    return errors;
  }

  const iconsRs = fs.exists(ICONS_RS) ? fs.readFile(ICONS_RS) : "";
  const enumBlock = iconsRs.match(/pub enum UiIcon \{([\s\S]*?)\n\}/)?.[1] ?? "";
  const diskPaths = iconDiskPaths(iconsRs, ICONS_RS);

  const seenImports = new Set<string>();
  for (const [index, entry] of ledger.icons.entries()) {
    const label = entry.electron ?? entry.electron_component ?? `#${index}`;
    const status = entry.status as Status | undefined;
    if (!STATUSES.includes(status as Status)) {
      errors.push(`${label}: status must be one of ${STATUSES.join("/")}`);
      continue;
    }
    const hasElectron = typeof entry.electron === "string";
    const hasComponent = typeof entry.electron_component === "string";
    if (hasElectron === hasComponent) {
      errors.push(`${label}: exactly one of electron/electron_component is required`);
      continue;
    }

    if (hasElectron) {
      seenImports.add(entry.electron!);
      const usage = electron.get(entry.electron!);
      if (!usage) {
        errors.push(`${entry.electron}: stale ledger entry — no lucide-react import in src/`);
      } else {
        if (entry.import_sites !== usage.sites)
          errors.push(
            `${entry.electron}: import_sites ${entry.import_sites} != scanned ${usage.sites}`,
          );
        const files = [...(entry.files ?? [])].sort();
        const scanned = [...usage.files].sort();
        if (JSON.stringify(files) !== JSON.stringify(scanned))
          errors.push(
            `${entry.electron}: files ${JSON.stringify(files)} != scanned ${JSON.stringify(scanned)}`,
          );
      }
      if (entry.lucide !== null && !/^[a-z0-9]+(-[a-z0-9]+)*$/.test(entry.lucide ?? ""))
        errors.push(`${entry.electron}: lucide must be a kebab-case name or null`);
    } else {
      for (const file of entry.files ?? []) {
        if (!listedFileExists(fs, file))
          errors.push(`${entry.electron_component}: listed file missing: ${file}`);
      }
    }

    if (status === "mapped") {
      const hasUiIcon = typeof entry.ui_icon === "string";
      const hasAsset = typeof entry.asset === "string";
      if (hasUiIcon || hasAsset) {
        if (!hasUiIcon || !hasAsset)
          errors.push(`${label}: ui_icon and asset must be mapped together`);
        else checkMapping(label, entry, enumBlock, iconsRs, diskPaths, fs, errors);
      }
      if (typeof entry.gpui !== "string" || !listedFileExists(fs, entry.gpui))
        errors.push(`${label}: mapped entries need an existing gpui path`);
    } else {
      if (entry.ui_icon !== null && entry.ui_icon !== undefined)
        errors.push(`${label}: ${status} entries must not map a ui_icon`);
      if (entry.asset !== null && entry.asset !== undefined)
        errors.push(`${label}: ${status} entries must not map an asset`);
      if (hasComponent && entry.import_sites !== undefined)
        errors.push(`${label}: ${status} component entries must not carry import_sites`);
      if (typeof entry.gpui === "string" && !listedFileExists(fs, entry.gpui))
        errors.push(`${label}: gpui path does not exist`);
      if (!entry.note) errors.push(`${label}: ${status} entries need a note`);
    }
  }

  for (const name of electron.keys()) {
    if (!seenImports.has(name))
      errors.push(`${name}: lucide-react import missing from icon-ledger.json`);
  }
  return errors;
}

/**
 * Text glyphs Electron renders as Lucide icons must not come back as
 * string literals in GPUI chrome. Electron-legitimate text glyphs are
 * excluded: the terminal find bar (`find.*` buttons use ↑/↓/× in
 * PaneTerminal.tsx too), keyboard-hint arrows, the `→` diff separator,
 * and `+`/`-` count suffixes — none of those are in the denylist.
 */
const FORBIDDEN_GLYPHS = ["×", "✎", "⚙", "ℹ", "⋯", "⊘", "▣", "⚠", "✓", "▶", "▾", "▸", "«", "»"];

function glyphAllowed(context: string, glyph: string): boolean {
  // The terminal find bar renders ↑/↓/× as text buttons in Electron's
  // PaneTerminal.tsx — GPUI keeps the same affordance.
  return glyph === "×" && /find\.(close|older|newer)/.test(context);
}

function scanForbiddenGlyphs(fs: Fs, srcDir: string): string[] {
  const violations: string[] = [];
  for (const file of walkFiles(fs, srcDir, /\.rs$/)) {
    const lines = fs.readFile(file).split("\n");
    lines.forEach((line, i) => {
      for (const glyph of FORBIDDEN_GLYPHS) {
        if (!line.includes(`"${glyph}"`)) continue;
        const context = lines.slice(Math.max(0, i - 8), i + 3).join("\n");
        if (glyphAllowed(context, glyph)) continue;
        violations.push(
          `${repoKey(file)}:${i + 1}: text glyph "${glyph}" — use a UiIcon asset`,
        );
      }
    });
  }
  return violations;
}

function run(fs: Fs): string[] {
  const ledger = JSON.parse(fs.readFile(LEDGER_PATH)) as Ledger;
  const electron = scanElectronIcons(fs, SRC_DIR);
  return [
    ...validateLedger(ledger, electron, fs),
    ...scanForbiddenGlyphs(fs, GPUI_SRC_DIR),
  ];
}

/* ------------------------------ self-test ------------------------------ */

/** In-memory fs keyed by repo-relative paths; absolute lookups are stripped. */
function memFs(files: Record<string, string>): Fs {
  const dirs = new Set<string>();
  for (const path of Object.keys(files)) {
    let cur = path.split("/").slice(0, -1).join("/");
    while (cur) {
      dirs.add(cur);
      cur = cur.split("/").slice(0, -1).join("/");
    }
  }
  return {
    readFile: (p) => {
      const k = repoKey(p);
      if (!(k in files)) throw new Error(`missing fixture ${k}`);
      return files[k];
    },
    exists: (p) => {
      const k = repoKey(p);
      return k in files || dirs.has(k);
    },
    isDirectory: (p) => dirs.has(repoKey(p)),
    listFiles: (dir) => {
      const k = repoKey(dir);
      const prefix = k === "." ? "" : `${k}/`;
      const names = new Set<string>();
      for (const f of Object.keys(files)) {
        if (f.startsWith(prefix)) {
          const rest = f.slice(prefix.length);
          if (rest) names.add(rest.split("/")[0]);
        }
      }
      for (const d of dirs) {
        if (prefix === "" || d.startsWith(prefix)) {
          const rest = prefix === "" ? d : d.slice(prefix.length);
          if (rest && !rest.includes("/")) names.add(rest);
        }
      }
      return [...names];
    },
  };
}

function fixtureLedger(): Ledger {
  return {
    schema_version: 1,
    issue: 874,
    program: 801,
    recorded_at: "2026-12-01",
    source_sha: "0".repeat(40),
    icons: [
      {
        electron: "XIcon",
        lucide: "x",
        gpui: "crates/herdr-ui/src/icons/registry.rs",
        ui_icon: "UiIcon::X",
        asset: "icons/x.svg",
        status: "mapped",
        import_sites: 1,
        files: ["web/src/a.tsx"],
        note: "fixture",
      },
    ],
  } as Ledger;
}

function fixtureFiles(ledger: Ledger, extra: Record<string, string> = {}): Record<string, string> {
  return {
    "docs/migration/ledger/icon.json": JSON.stringify(ledger),
    "web/src/a.tsx": `import { XIcon } from "lucide-react";\n`,
    "crates/herdr-ui/src/icons/registry.rs": `pub enum UiIcon {\n    X,\n}\n// "icons/x.svg"\n"x" => include_bytes!("../../assets/icons/actions/x.svg"),\n`,
    "crates/herdr-ui/assets/icons/actions/x.svg": `<svg xmlns="http://www.w3.org/2000/svg"><path stroke="currentColor"/></svg>`,
    "crates/herdr-ui/src/app.rs": "",
    ...extra,
  };
}

function selfTest(): string[] {
  const failures: string[] = [];
  const check = (name: string, files: Record<string, string>, mustContain: string) => {
    const errors = run(memFs(files));
    if (!errors.some((e) => e.includes(mustContain)))
      failures.push(`${name}: expected violation containing "${mustContain}" (got: ${errors.join("; ") || "none"})`);
  };
  const checkClean = (name: string, files: Record<string, string>) => {
    const errors = run(memFs(files));
    if (errors.length > 0) failures.push(`${name}: expected clean run (got: ${errors.join("; ")})`);
  };

  // Positive control — a minimal consistent ledger passes.
  checkClean("fixture baseline", fixtureFiles(fixtureLedger()));
  for (const [paths, root] of [[posix, "/work/app"], [win32, "C:\\work\\app"]] as const) {
    const file = paths.join(root, "web", "src", "a.tsx");
    if (repoKey(file, root, paths) !== "web/src/a.tsx") failures.push(`wrong key: ${file}`);
    for (const outside of [root + "-other/a.tsx", paths.join(root, "..", "a.tsx"),
      ...(paths === win32 ? ["D:\\work\\app\\a.tsx"] : [])]) {
      try {
        repoKey(outside, root, paths);
        failures.push(`accepted outside path: ${outside}`);
      } catch (error) {
        if (!(error instanceof Error && error.message.startsWith("outside repository:"))) throw error;
      }
    }
  }
  for (const file of ["web/other/a.tsx", "web/src/b.tsx"]) {
    const ledger = fixtureLedger();
    ledger.icons[0].files = [file];
    check("wrong import path", fixtureFiles(ledger), "!= scanned");
  }

  // Negative: a lucide import with no ledger entry.
  check(
    "unmapped import",
    fixtureFiles(fixtureLedger(), { "web/src/a.tsx": `import { YIcon } from "lucide-react";\n` }),
    "missing from icon-ledger.json",
  );
  // Negative: stale entry after the Electron import is removed.
  {
    const files = fixtureFiles(fixtureLedger(), { "web/src/a.tsx": "export {};\n" });
    check("stale entry", files, "stale ledger entry");
  }
  // Negative: mapped variant missing from the UiIcon enum.
  {
    const ledger = fixtureLedger();
    ledger.icons[0].ui_icon = "UiIcon::DoesNotExist";
    check("missing variant", fixtureFiles(ledger), "missing from icons.rs enum");
  }
  // Negative: bundled asset deleted.
  {
    const files = fixtureFiles(fixtureLedger());
    delete files["crates/herdr-ui/assets/icons/actions/x.svg"];
    check("missing asset", files, "bundled asset missing");
  }
  // Negative: import_sites drift.
  {
    const ledger = fixtureLedger();
    ledger.icons[0].import_sites = 7;
    check("import_sites drift", fixtureFiles(ledger), "import_sites 7 != scanned 1");
  }
  // Negative: forbidden glyph substitution returns.
  check(
    "glyph substitution",
    fixtureFiles(fixtureLedger(), { "crates/herdr-ui/src/app.rs": `div().child("✎")\n` }),
    'text glyph "✎"',
  );
  // Positive: the find-bar × text button is Electron parity, not a violation.
  checkClean(
    "find bar glyph",
    fixtureFiles(fixtureLedger(), {
      "crates/herdr-ui/src/app.rs": `Button::new("find.close.p1", "×")\nlet older = "↑";\n`,
    }),
  );

  // The real repo must pass.
  {
    const errors = run(nodeFs);
    if (errors.length > 0)
      failures.push(`repo check failed: ${errors.slice(0, 8).join("; ")}`);
  }
  return failures;
}

/* --------------------------------- main --------------------------------- */

if (process.argv.includes("--self-test")) {
  const failures = selfTest();
  if (failures.length > 0) {
    console.error("icon-ledger self-test FAILED:");
    for (const f of failures) console.error(`  - ${f}`);
    process.exit(1);
  }
  console.log("icon-ledger self-test passed.");
  process.exit(0);
}

const errors = run(nodeFs);
if (errors.length > 0) {
  console.error("icon-ledger check FAILED:");
  for (const e of errors) console.error(`  - ${e}`);
  process.exit(1);
}
console.log("icon-ledger check passed.");
