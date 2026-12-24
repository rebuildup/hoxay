/**
 * Bundles the GPUI product host (`herdr-ui`) as `hoxay.app` on macOS
 * and `hoxay-windows-x64/hoxay.exe` on Windows (issue #728, #744;
 * program #718/#720).
 *
 * The native shell is the desktop product path; the Electron/web build
 * remains the fallback. Output: `native-dist.noindex/hoxay.app` /
 * `native-dist.noindex/hoxay-windows-x64/` (gitignored). The `.noindex`
 * suffix keeps the whole output root out of the macOS Spotlight index
 * so build artifacts never surface as launch candidates next to the
 * managed app (rebuildup/hoxay#1145; `.metadata_never_index` markers
 * are ignored by current macOS — rebuildup/pc-setup#493).
 *
 *   bun scripts/build/native.ts            # debug binary (fast, dev smoke)
 *   bun scripts/build/native.ts --release  # release binary (distribution)
 *   bun scripts/build/native.ts --ui cpui  # CPUI candidate bundle (#1007)
 *
 * `--ui cpui` builds `ui-cpui`/`hoxay-cpui` into a *separate* bundle
 * (`native-dist.noindex/hoxay-cpui.app` / `hoxay-cpui-windows-x64/`, bundle id
 * `…herdr-t3.cpui`) so the GPUI product path stays the default — the
 * switch waits for the ADR-0041 equivalence evidence (issue #1007).
 *
 * The bundle reuses `docs/brand/icons/icon.icns` from scripts/icons/generate-brand.ts
 * and keeps bundle id `com.github.rebuildup.herdr-t3` — the appId rename
 * is deferred to the native distribution boundary per
 * docs/migration/brand.md (separate ADR + migrate story).
 */
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync, copyFileSync, chmodSync, readdirSync, cpSync } from "node:fs";
import { join, sep } from "node:path";

const ROOT = join(import.meta.dir, "../..");
const PROFILE = process.argv.includes("--release") ? "--release" : "";
const IS_WINDOWS = process.platform === "win32";
// `--ui cpui` selects the CPUI candidate; default stays the GPUI
// product host (ADR-0041 §2 — no default switch before equivalence).
const UI_FLAG = process.argv.indexOf("--ui");
const UI = UI_FLAG >= 0 ? process.argv[UI_FLAG + 1] : "gpui";
if (UI !== "gpui" && UI !== "cpui") {
  throw new Error(`--ui must be "gpui" or "cpui", got "${UI}"`);
}
const IS_CPUI = UI === "cpui";
// macOS bundles as hoxay.app / hoxay-cpui.app; Windows ships a plain
// directory with the product exe — there is no bundle format to
// construct (issue #744).
const BUNDLE_NAME = IS_CPUI ? "hoxay-cpui" : "hoxay";
const OUT = join(
  ROOT,
  "native-dist.noindex",
  IS_WINDOWS
    ? IS_CPUI
      ? "hoxay-cpui-windows-x64"
      : "hoxay-windows-x64"
    : `${BUNDLE_NAME}.app`,
);
const ICON = join(ROOT, "docs", "brand", "icons", "icon.icns");
// hoxay-owned lifecycle scripts (rebuildup/hoxay#1666) ship inside the
// bundle so the installed app can stage/apply/rollback updates from
// published artifacts without pc-setup or a source toolchain. The GUI
// resolves them relative to its own executable (update.rs).
const LIFECYCLE = join(ROOT, "lifecycle");
// lifecycle/tests/ holds the contract suites — they run from the
// repository, are not a runtime dependency, and must not ship inside
// the signed bundle (rebuildup/hoxay#1699).
const LIFECYCLE_TESTS = join(LIFECYCLE, "tests");
const withoutLifecycleTests = (src: string) =>
  src !== LIFECYCLE_TESTS && !src.startsWith(LIFECYCLE_TESTS + sep);

const pkg = JSON.parse(readFileSync(join(ROOT, "package.json"), "utf8")) as { version: string };

// Build identifier for CFBundleVersion (issue #1614): the marketing
// version alone cannot distinguish two builds of the same version, so
// the bundle version embeds the commit — same stamp order as
// crates/ui-cpui/build.rs (env wins, else git HEAD).
function buildCommit(): string {
  for (const v of ["HOXAY_COMMIT", "HERDR_T3_COMMIT"]) {
    const s = process.env[v]?.trim();
    if (s) return s.slice(0, 8);
  }
  try {
    return execFileSync("git", ["rev-parse", "--short=8", "HEAD"], {
      cwd: ROOT,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    }).trim();
  } catch {
    return "unknown";
  }
}
const BUNDLE_VERSION = `${pkg.version}.${buildCommit()}`;

// crates/terminal-core links the native libghostty-vt archive; on a clean
// checkout (managed installs, fresh clones) it must be built first —
// ensure-native.sh is a no-op when the artifact already exists (#746).
// On Windows the script runs through Git Bash (it is a bash script).
const ensureNative = join(ROOT, "scripts", "ghostty-vt", "ensure-native.sh");
if (IS_WINDOWS) {
  execFileSync("bash", [ensureNative], { cwd: ROOT, stdio: "inherit" });
} else {
  execFileSync(ensureNative, [], { cwd: ROOT, stdio: "inherit" });
}

execFileSync(
  "cargo",
  ["build", "-p", IS_CPUI ? "ui-cpui" : "herdr-ui", PROFILE].filter(Boolean),
  {
    cwd: ROOT,
    stdio: "inherit",
  },
);

const binName = IS_WINDOWS
  ? IS_CPUI
    ? "hoxay-cpui.exe"
    : "herdr-ui.exe"
  : IS_CPUI
    ? "hoxay-cpui"
    : "herdr-ui";
const binSrc = join(ROOT, "target", PROFILE ? "release" : "debug", binName);
if (!existsSync(binSrc)) throw new Error(`missing binary: ${binSrc}`);

if (IS_WINDOWS) {
  mkdirSync(OUT, { recursive: true });
  // Product executable name is `hoxay` / `hoxay-cpui`; the cargo target
  // stays `herdr-ui` / `ui-cpui` (internal runtime name,
  // brand-migration.md).
  copyFileSync(binSrc, join(OUT, `${BUNDLE_NAME}.exe`));
  // zig's Windows emit is a DLL + import lib, not a COFF archive —
  // the exe cannot start without the runtime DLLs beside it. Copy
  // every DLL the native build produced (today: ghostty-vt.dll).
  const nativeDir = join(ROOT, "native");
  if (existsSync(nativeDir)) {
    for (const f of readdirSync(nativeDir)) {
      if (f.endsWith(".dll")) copyFileSync(join(nativeDir, f), join(OUT, f));
    }
  }
  writeFileSync(
    join(OUT, "VERSION.txt"),
    `${pkg.version}\nwindows-x64\n${PROFILE ? "release" : "debug"}\nui=${UI}\n`,
  );
  if (existsSync(LIFECYCLE)) {
    cpSync(LIFECYCLE, join(OUT, "lifecycle"), { recursive: true, filter: withoutLifecycleTests });
    for (const f of readdirSync(join(OUT, "lifecycle"))) {
      if (f.endsWith(".ps1")) continue;
      chmodSync(join(OUT, "lifecycle", f), 0o755);
    }
  }
  console.log(`native bundle: ${OUT}`);
  process.exit(0);
}

const contents = join(OUT, "Contents");
mkdirSync(join(contents, "MacOS"), { recursive: true });
mkdirSync(join(contents, "Resources"), { recursive: true });

// Product executable name is `hoxay` / `hoxay-cpui`; the cargo target
// stays `herdr-ui` / `ui-cpui` (internal runtime name,
// brand-migration.md three-layer model). The CPUI candidate gets a
// distinct bundle id so it can sit beside the GPUI product app.
copyFileSync(binSrc, join(contents, "MacOS", BUNDLE_NAME));
chmodSync(join(contents, "MacOS", BUNDLE_NAME), 0o755);

if (existsSync(ICON)) {
  copyFileSync(ICON, join(contents, "Resources", "icon.icns"));
} else {
  console.warn("docs/brand/icons/icon.icns missing — run `bun scripts/icons/generate-brand.ts` first");
}

// Bundle the hoxay-owned lifecycle under Resources so the installed
// app resolves it next to its own executable (update.rs). Copied
// before codesign so the scripts are covered by the signature.
if (existsSync(LIFECYCLE)) {
  const dest = join(contents, "Resources", "hoxay-lifecycle");
  cpSync(LIFECYCLE, dest, { recursive: true, filter: withoutLifecycleTests });
  for (const f of readdirSync(dest)) {
    if (f.endsWith(".sh")) chmodSync(join(dest, f), 0o755);
  }
}

const plist = `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
\t<key>CFBundleDevelopmentRegion</key><string>en</string>
\t<key>CFBundleExecutable</key><string>${BUNDLE_NAME}</string>
\t<key>CFBundleIdentifier</key><string>com.github.rebuildup.herdr-t3${IS_CPUI ? ".cpui" : ""}</string>
\t<key>CFBundleName</key><string>${BUNDLE_NAME}</string>
\t<key>CFBundleDisplayName</key><string>${BUNDLE_NAME}</string>
\t<key>CFBundlePackageType</key><string>APPL</string>
\t<key>CFBundleShortVersionString</key><string>${pkg.version}</string>
\t<key>CFBundleVersion</key><string>${BUNDLE_VERSION}</string>
\t<key>CFBundleIconFile</key><string>icon</string>
\t<key>LSMinimumSystemVersion</key><string>13.0</string>
\t<key>NSHighResolutionCapable</key><true/>
\t<key>NSSupportsAutomaticGraphicsSwitching</key><false/>
</dict>
</plist>
`;
writeFileSync(join(contents, "Info.plist"), plist);

// Ad-hoc signature: local launch + dev distribution. Developer ID
// signing/notarization is a release-pipeline concern (pc-setup), not
// this script.
if (process.platform === "darwin") {
  try {
    execFileSync("codesign", ["--force", "--deep", "--sign", "-", OUT], { stdio: "inherit" });
  } catch {
    console.warn("codesign failed — bundle still usable for local launch");
  }
}

console.log(`native bundle: ${OUT}`);
